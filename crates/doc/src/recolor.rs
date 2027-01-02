//! The colour visitor that recolouring shares: Edit Colors, Recolor Artwork and the live colour
//! adjustment effects walk an object's colours through [`recolor_node`] and decide what each
//! colour, mesh point and image becomes through a [`ColorVisitor`].

use std::sync::Arc;

use vectorcraft_color::{Color, Paint};

use crate::color_mask::ColorMask;
use crate::{AppearanceItem, Document, Node, NodeKind};

/// What a recolouring pass does to the colours it meets.
pub trait ColorVisitor {
    /// A fill's or stroke's paint (an object's, a text run's or a type path's) or the solid paint
    /// of a gradient-mesh point linked to a swatch: true when it changed.
    fn paint(&mut self, p: &mut Paint) -> bool;
    /// The colour of one gradient-mesh point that isn't linked to a swatch.
    fn color(&mut self, c: Color) -> Color;
    /// The key of image `key` recoloured, `None` when it stays as it is. `masked`: a color
    /// mask hides pixels of it.
    fn image(&mut self, key: &str, embedded_profile: bool, masked: bool) -> Option<String>;
    /// A linked image keeps its file unless a pass supplies a new key for it. A pass that
    /// embeds those pixels clears the link on this placement.
    fn linked_image(&mut self, _im: &mut crate::ImageObject, _embedded_profile: bool) -> Option<String> {
        None
    }
    /// Recolor `n`, an image with a color mask made from its pixels ([`ColorMask::made_for`]), when the pass
    /// gives it the masked pixels: whether it changed. By default `None`, and it is recolored as the other
    /// images are, and its mask by [`Self::color_mask`].
    fn masked_image(&mut self, _n: &mut Node) -> Option<bool> {
        None
    }
    /// Bring `mask`, the color mask of an image whose key [`Self::image`] changed from `own` to
    /// `new`, along with the image's colors. By default it stays as it is, and the engine makes the
    /// masked pixels again from the new ones.
    fn color_mask(&mut self, _mask: &mut ColorMask, _own: &str, _new: &str) {}
    /// Whether the pass recolors the fills and strokes of type paths with their type.
    fn type_paths(&self) -> bool {
        false
    }
    /// Whether the pass recolors child `n` of a container: false leaves `n` and everything inside
    /// it as they are.
    fn enters(&mut self, _n: &Node) -> bool {
        true
    }
}

/// What a recolouring pass reaches: fills (including colorized image fills and gradient-mesh
/// points), strokes and the pixels of images without a colorize paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reach {
    pub fill: bool,
    pub stroke: bool,
    pub images: bool,
}

impl Reach {
    /// Every color the visitor changes.
    pub const ALL: Reach = Reach { fill: true, stroke: true, images: true };
}

/// Recolor `n` and everything inside it through `v`: the paints of its fills and strokes and of
/// its text runs (its type path too when [`ColorVisitor::type_paths`] says so), its gradient-mesh
/// points and an image's pixels (a linked image's through [`ColorVisitor::linked_image`]; colorized images keep
/// their pixels), with its color mask. This also recolors the separation source paints on appearance rows and text runs,
/// and the retained instance stain. Members that change are replaced by copies, and the others
/// stay shared. Returns the number of paints, meshes and images that changed. A paint on an
/// appearance row or text run and its kept source count as one if either changes.
pub fn recolor_node(n: &mut Node, reach: Reach, v: &mut dyn ColorVisitor) -> usize {
    let mut changed = 0;
    let colorized = matches!(&n.kind, NodeKind::Image(_)) && n.extras().colorize.is_some();
    if colorized
        && reach.fill
        && let Some(paint) = n.extras_mut().colorize.as_deref_mut()
    {
        changed += v.paint(paint) as usize;
    }
    changed += recolor_items(&mut n.appearance.items, reach, v);
    if reach.fill
        && let Some(stain) = n.extras_if_any().and_then(|e| e.plate_stain.as_deref_mut())
    {
        changed += v.paint(stain) as usize;
    }
    let embedded_profile = n.extras().embedded_profile;
    let masked = matches!((&n.kind, Document::color_mask_of(n)), (NodeKind::Image(im), Some(m)) if m.made_for(im) && m.key != im.key);
    let has_mask = matches!((&n.kind, Document::color_mask_of(n)), (NodeKind::Image(im), Some(m)) if m.made_for(im));
    let settled = if has_mask && reach.images && !colorized { v.masked_image(n) } else { None };
    changed += usize::from(settled == Some(true));
    // The key of an image's pixels before and after they are recoloured.
    let mut recoloured: Option<(String, String)> = None;
    match &mut n.kind {
        NodeKind::Text(t) => {
            changed += recolor_text(t, reach, v);
        }
        NodeKind::Mesh(m) if reach.fill => {
            let mut ch = false;
            for p in &mut m.points {
                if p.swatch.is_some() {
                    let mut paint = p.paint();
                    if v.paint(&mut paint) {
                        p.set_paint(&paint);
                        ch = true;
                    }
                    continue;
                }
                let c = v.color(p.color);
                ch |= c != p.color;
                p.color = c;
            }
            changed += ch as usize;
        }
        // An image holding its own pixels is a glyph's (emoji in outlined type): it keeps its
        // colours, as the glyph does in type.
        NodeKind::Image(im) if reach.images && !colorized && im.pixels.is_none() && settled.is_none() => {
            let key = if im.link.is_some() { v.linked_image(im, embedded_profile) } else { v.image(&im.key, embedded_profile, masked) };
            if let Some(k) = key {
                recoloured = Some((std::mem::replace(&mut im.key, k.clone()), k));
                changed += 1;
            }
        }
        _ => {
            for c in n.children_mut().into_iter().flatten() {
                if !v.enters(c) {
                    continue;
                }
                let mut m = (**c).clone();
                let k = recolor_node(&mut m, reach, v);
                if k > 0 {
                    *c = Arc::new(m);
                    changed += k;
                }
            }
        }
    }
    if let Some((own, new)) = recoloured
        && Document::color_mask_of(n).is_some_and(|m| m.from == own)
        && let Some(m) = n.extras_mut().color_mask.as_deref_mut()
    {
        v.color_mask(m, &own, &new);
    }
    changed
}

/// Recolor text runs and the appearance rows of their type path.
fn recolor_text(t: &mut crate::TextObject, reach: Reach, v: &mut dyn ColorVisitor) -> usize {
    let mut changed = 0;
    for r in &mut t.runs {
        if reach.fill {
            let source = r.style.fill_plate_source.as_deref_mut().is_some_and(|p| v.paint(p));
            changed += (v.paint(&mut r.style.fill) || source) as usize;
        }
        if reach.stroke {
            let source = r.style.stroke_plate_source.as_deref_mut().is_some_and(|p| v.paint(p));
            changed += (v.paint(&mut r.style.stroke) || source) as usize;
        }
    }
    if let Some(path) = t.type_path_paint.as_deref_mut().filter(|_| v.type_paths()) {
        changed += recolor_items(&mut path.items, reach, v);
    }
    changed
}

/// Recolor each reached row and count it once if either paint changes.
fn recolor_items(items: &mut [AppearanceItem], reach: Reach, v: &mut dyn ColorVisitor) -> usize {
    let mut changed = 0;
    for item in items {
        let (paint, source) = match item {
            AppearanceItem::Fill(l) if reach.fill => (&mut l.paint, &mut l.plate_source),
            AppearanceItem::Stroke(l) if reach.stroke => (&mut l.paint, &mut l.plate_source),
            _ => continue,
        };
        let source = source.as_deref_mut().is_some_and(|p| v.paint(p));
        changed += usize::from(v.paint(paint) || source);
    }
    changed
}

/// Apply `f` to the solid colour or gradient stops of a paint, with their swatch link and tint
/// ([`Paint::map_links`]); a gradient that changes is no longer its gradient swatch's. Returns
/// whether anything changed.
pub fn map_links(p: &mut Paint, f: &dyn Fn(&mut Color, &mut Option<String>, &mut f32) -> bool) -> bool {
    let changed = p.map_links(&mut |c, l, t| f(c, l, t));
    if changed && let Paint::Gradient(g) = p {
        g.swatch = None;
    }
    changed
}

/// [`map_links`] for an `f` that gives the paint other colors: each gradient stop that `f` changes also
/// loses its process plates, which belong to the color it had and are not in the color it shows now.
pub fn replace_links(p: &mut Paint, f: &dyn Fn(&mut Color, &mut Option<String>, &mut f32) -> bool) -> bool {
    // Whether `f` changed each color. The stops come first, in their order.
    let replaced = std::cell::RefCell::new(vec![]);
    let changed = map_links(p, &|c, l, t| {
        let new = f(c, l, t);
        replaced.borrow_mut().push(new);
        new
    });
    if let Paint::Gradient(g) = p {
        for (stop, _) in g.gradient.stops.iter_mut().zip(replaced.into_inner()).filter(|(_, new)| *new) {
            stop.plates = None;
        }
    }
    changed
}

/// Apply `f` to a paint's colours; a colour that changes loses its swatch link. Returns whether
/// anything changed.
pub fn map_paint(p: &mut Paint, f: &dyn Fn(Color) -> Color) -> bool {
    map_links(p, &|c, link, _| {
        let n = f(*c);
        if n == *c {
            return false;
        }
        *c = n;
        *link = None;
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, CharStyle, NodeId, text::TextObject};

    /// The process plates of a gradient stop go with the color they were printed beside, and stay on
    /// a stop whose color stays.
    #[test]
    fn a_replaced_gradient_stop_loses_its_plates() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
        let plates = Some([0.1, 0.0, 0.0, 0.0]);
        let stop = |at, color| GradientStop { swatch: Some("Ink".into()), plates, ..GradientStop::new(at, color) };
        let gradient = Gradient::new(GradientKind::Linear, vec![stop(0.0, Color::WHITE), stop(1.0, Color::BLACK)]);
        let linked = GradientPaint { swatch: Some("Dusk".into()), ..GradientPaint::new(gradient) };
        let red = Color::rgb(1.0, 0.0, 0.0);
        for (from, kept) in [(Color::BLACK, vec![plates, None]), (red, vec![plates, plates])] {
            let mut paint = Paint::Gradient(Box::new(linked.clone()));
            let changed = replace_links(&mut paint, &|c, _, _| {
                let hit = *c == from;
                if hit {
                    *c = red;
                }
                hit
            });
            let Paint::Gradient(g) = &paint else { panic!("no gradient") };
            assert_eq!(g.gradient.stops.iter().map(|s| s.plates).collect::<Vec<_>>(), kept);
            assert_eq!((changed, g.swatch.is_none()), (from == Color::BLACK, from == Color::BLACK));
        }
    }

    #[test]
    fn recolor_reaches_kept_fills_in_appearance_and_type_path_rows() {
        struct ReplaceBlack;
        impl ColorVisitor for ReplaceBlack {
            fn paint(&mut self, paint: &mut Paint) -> bool {
                map_paint(paint, &|color| ReplaceBlack.color(color))
            }
            fn color(&mut self, color: Color) -> Color {
                if color == Color::BLACK { Color::WHITE } else { color }
            }
            fn image(&mut self, _: &str, _: bool, _: bool) -> Option<String> {
                None
            }
            fn type_paths(&self) -> bool {
                true
            }
        }

        let mut appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
        appearance.fill_mut().unwrap().plate_source = Some(Box::new(Paint::solid(Color::BLACK)));
        let style = CharStyle { fill: Paint::None, stroke: Paint::None, ..CharStyle::default() };
        let mut text = TextObject::point(craft_geom::Point::ZERO, "Text", style);
        text.type_path_paint = Some(Box::new(appearance.clone()));
        let mut node = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        node.appearance = appearance.into();

        assert_eq!(recolor_node(&mut node, Reach::ALL, &mut ReplaceBlack), 2);
        let NodeKind::Text(text) = &node.kind else { panic!("expected text") };
        for ap in [&*node.appearance, text.type_path_paint.as_deref().unwrap()] {
            let fill = ap.fill().unwrap();
            assert!(fill.paint.is_none());
            assert_eq!(fill.plate_source.as_deref(), Some(&Paint::solid(Color::WHITE)));
        }
    }
}
