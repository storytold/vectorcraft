//! Preferences › General › Show Clipped Art in Isolation Mode
//! ([`RenderOptions::clipped_art_in_isolation`]): the art that clipping paths hide of the isolated
//! object.

use vectorcraft_doc::OpacityMask;

use super::paint::cut_tolerance;
use super::{
    Arc, BezPath, BlendMode, Compose, Composite, Document, FillRule, Frame, Mix, Node, NodeId, NodeKind, Rect, RenderContext, RenderOptions,
    Renderer, fill_rule, group,
};
use crate::guard;

/// The region a clipping path clips to, `None` for a path that hides everything it clips.
type Region = Option<Arc<(BezPath, FillRule)>>;

/// The isolated art of a frame and what clips it.
struct ClippedArt<'d> {
    isolated: NodeId,
    /// The members of the isolated layer or group without its clipping path, or the isolated object.
    art: Vec<Arc<Node>>,
    /// The clipping paths of the isolated object and of the layers and groups it is in, outermost first.
    clips: Vec<&'d Arc<Node>>,
    /// The opacity of the isolated layer or group and of those it is in, multiplied.
    opacity: f32,
    /// The blend modes other than Normal of those of them in no container that isolates blending,
    /// outermost first.
    blends: Vec<vectorcraft_color::BlendMode>,
    /// Whether a container on the path isolates blending.
    isolates_blending: bool,
    /// The enabled opacity masks of the same layers and groups.
    masks: Vec<&'d OpacityMask>,
    /// Whether the members of the innermost of them knock each other out.
    knockout: bool,
    /// The least Dim Images of the layers among them, from 0 to 1.
    dim_images: Option<f32>,
    /// The least Dim All Art template percentage of the layers among them, from 0 to 1.
    template_dim: Option<f32>,
}

impl RenderOptions {
    /// Whether a frame of `doc` can show art outside the clipping paths of the isolated object
    /// ([`Self::clipped_art_in_isolation`]): that art reaches past the bounds of its clip group.
    pub fn shows_clipped_art(&self, doc: &Document) -> bool {
        !self.outline
            && self.clipped_art_in_isolation
            && self
                .isolated
                .and_then(|id| doc.ancestry(id))
                .is_some_and(|path| path.iter().any(|id| doc.node(*id).is_some_and(|n| n.clipping_path().is_some())))
    }
}

impl Renderer {
    /// Draw the isolated art outside its clipping paths over the page, dimmed to
    /// [`RenderOptions::isolation_dim`], and, when requested, outline those paths in the color of
    /// the object's layer.
    pub(super) fn draw_art_outside_clips(&mut self, ctx: &mut RenderContext, f: &Frame) {
        let Some(found) = self.clipped_isolated_art(f) else { return };
        let regions: Vec<Region> = found.clips.iter().map(|clip| self.frame_clip_of(f, clip)).collect();
        let outer = (
            std::mem::replace(&mut self.isolation_settled, true),
            std::mem::replace(&mut self.knockout, found.knockout),
            std::mem::replace(&mut self.dim_images, found.dim_images),
            std::mem::replace(&mut self.template_dim, found.template_dim),
        );
        self.draw_outside(ctx, f, &found, &regions);
        (self.isolation_settled, self.knockout, self.dim_images, self.template_dim) = outer;
        if !f.opts.clipped_art_outlines {
            return;
        }
        let [r, g, b] = f.doc.layer_color(found.isolated);
        for (path, _) in regions.iter().flatten().map(Arc::as_ref) {
            let cut = guard::needs_cut(path.control_box(), f.view).then(|| guard::clip_stroke(path, guard::band(f.visible, 0.0), cut_tolerance(f)));
            self.hairline(ctx, f, cut.as_ref().unwrap_or(path), [r, g, b, 255]);
        }
    }

    /// Draw the art of `found` outside `regions`, those of its clipping paths, through its opacity
    /// masks.
    fn draw_outside(&mut self, ctx: &mut RenderContext, f: &Frame, found: &ClippedArt, regions: &[Region]) {
        let dim = f.opts.isolation_dim.clamp(0.0, 1.0);
        if dim <= 0.0 {
            return;
        }
        let bounds = self.bounds_of_all(f, &found.art);
        let Some((r, sub)) = group::area(ctx, f, bounds) else { return };
        let mut coverage = self.outside_coverage(&sub, r, regions);
        if coverage.iter().all(|&c| c == 0) {
            return;
        }
        for mask in &found.masks {
            let Some(values) = self.object_mask_values(&sub, mask, r.w, r.h) else { return };
            for (c, v) in coverage.iter_mut().zip(values) {
                *c = ((u16::from(*c) * u16::from(v) + 127) / 255) as u8;
            }
        }
        let tpl = found.template_dim.unwrap_or(1.0);
        let comp = Composite { opacity: dim * found.opacity * tpl, mask: Some(group::Mask::Scale(coverage)), bounds, ..Default::default() };
        self.draw_blended(ctx, f, found, &found.blends, comp);
    }

    /// Draw the art of `found` in groups with the blend modes `blends`, outermost first, nested in
    /// each other as the containers they come from are. `comp` is the outermost group without its
    /// blending. The offscreen budget of [`Self::group`] applies: three such groups that fill the
    /// view blend in a layer of their own.
    fn draw_blended(&mut self, ctx: &mut RenderContext, f: &Frame, found: &ClippedArt, blends: &[vectorcraft_color::BlendMode], comp: Composite) {
        let (blend, inner) = blends.split_first().map_or((vectorcraft_color::BlendMode::Normal, blends), |(b, inner)| (*b, inner));
        let innermost = inner.is_empty();
        let bounds = comp.bounds;
        let comp = Composite {
            blend,
            isolated: innermost && found.isolates_blending,
            blends: !innermost || self.children_blend(f.symbols, &found.art),
            ..comp
        };
        self.group(ctx, f, comp, &mut |r, c, fr| {
            if innermost {
                r.draw_children(c, fr, &found.art, found.knockout);
            } else {
                r.draw_blended(c, fr, found, inner, Composite { bounds, ..Default::default() });
            }
        });
    }

    /// The inverse coverage of the clip intersection in the sub-frame `f`.
    fn outside_coverage(&mut self, f: &Frame, r: group::Region, regions: &[Region]) -> Vec<u8> {
        let full = || vec![255; usize::from(r.w) * usize::from(r.h)];
        let Some(regions) = regions.iter().map(Option::as_deref).collect::<Option<Vec<_>>>() else { return full() };
        let Some(((path, rule), outer)) = regions.split_last() else { return full() };
        let mut ctx = f.offscreen_context(r.w, r.h);
        ctx.set_transform(f.view);
        for (clip, rule) in outer {
            ctx.set_fill_rule(fill_rule(*rule));
            ctx.push_layer(Some(clip), Some(BlendMode::new(Mix::Normal, Compose::SrcOver)), None, None, None);
        }
        ctx.set_paint(f.ink.fixed([255, 255, 255, 255]));
        self.fill_effect_path(&mut ctx, f, path, *rule);
        for _ in outer {
            ctx.pop_layer();
        }
        // Preserve the page picture for the overlay composite.
        let picture = self.picture.take();
        let clipped = self.finish(&mut ctx, self.raster);
        self.picture = picture;
        clipped.data().iter().map(|p| 255 - p.a).collect()
    }

    /// The box that the objects `art` are drawn offscreen in, `None` when one of them has none.
    fn bounds_of_all(&mut self, f: &Frame, art: &[Arc<Node>]) -> Option<Rect> {
        let mut all: Option<Rect> = None;
        for a in art {
            let b = self.offscreen_bounds_of(f, a)?;
            all = Some(all.map_or(b, |r| r.union(b)));
        }
        all
    }

    /// The isolated art when frame `f` shows what clipping paths hide of it. `None` with the option
    /// off, in Outline mode (which clips nothing), while an opacity mask is edited, and when the art
    /// is hidden, is not clipped or is itself a clipping path. `None` too in a live object and in a
    /// layer or group that does not show its members as they are stored ([`draws_its_members`]).
    fn clipped_isolated_art<'d>(&self, f: &Frame<'d>) -> Option<ClippedArt<'d>> {
        if !f.opts.shows_clipped_art(f.doc) || f.doc.mask_edit.is_some() {
            return None;
        }
        let doc = f.doc;
        let isolated = f.opts.isolated?;
        let mode = self.layer_mode(f);
        let mut siblings = doc.layers.as_slice();
        let mut found = ClippedArt {
            isolated,
            art: vec![],
            clips: vec![],
            opacity: 1.0,
            blends: vec![],
            isolates_blending: false,
            masks: vec![],
            knockout: doc.page_knockout,
            dim_images: None,
            template_dim: None,
        };
        for id in doc.ancestry(isolated)? {
            let node = siblings.iter().find(|n| n.id == id)?;
            let outlined = mode.inside(node).is_some_and(|m| m.outline);
            if outlined || crate::node_checks::left_out(f.opts, doc, node) || found.clips.iter().any(|clip| clip.id == id) {
                return None;
            }
            let own = node.clipping_path();
            let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &node.kind else {
                found.art = whole(node, isolated);
                break;
            };
            if !draws_its_members(node) {
                found.art = if own.is_none() { whole(node, isolated) } else { vec![] };
                break;
            }
            found.clips.extend(own);
            found.opacity *= node.opacity.clamp(0.0, 1.0);
            if node.blend != vectorcraft_color::BlendMode::Normal && !found.isolates_blending {
                found.blends.push(node.blend);
            }
            found.isolates_blending |= node.isolate;
            found.masks.extend(node.extras().mask.as_deref().filter(|m| !m.disabled));
            found.knockout = node.knocks_out(found.knockout);
            if let NodeKind::Layer { dim_images: Some(p), dim_all_art, .. } = &node.kind
                && f.opts.dim_templates
                && !f.opts.skip_templates
            {
                let dim = f32::from(*p).clamp(0.0, 100.0) / 100.0;
                if node.is_template() && *dim_all_art {
                    found.template_dim = Some(found.template_dim.map_or(dim, |o| o.min(dim)));
                } else {
                    found.dim_images = Some(found.dim_images.map_or(dim, |o| o.min(dim)));
                }
            }
            siblings = children;
            if id == isolated {
                let own = own.map(|clip| clip.id);
                found.art = children.iter().filter(|n| Some(n.id) != own).cloned().collect();
            }
        }
        (!found.clips.is_empty() && !found.art.is_empty() && found.opacity > 0.0).then_some(found)
    }
}

/// `node`, drawn as an object, when it is the isolated one.
fn whole(node: &Arc<Node>, isolated: NodeId) -> Vec<Arc<Node>> {
    if node.id == isolated { vec![node.clone()] } else { vec![] }
}

/// Whether layer or group `n` shows its members where they are stored and in their own colors: it is
/// no compound shape or Image Trace object, and its visible effects are only shadows, glows, feathers
/// and Gaussian blurs.
fn draws_its_members(n: &Node) -> bool {
    let keeps = |id: &str| matches!(id, "stylize.dropShadow" | "stylize.innerGlow" | "stylize.outerGlow" | "stylize.feather" | "blur.gaussian");
    !n.is_compound_shape() && n.extras().trace.is_none() && n.appearance.effects.iter().all(|e| !e.visible || keeps(&e.id))
}
