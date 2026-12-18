//! Dynamic symbols (Symbol Options › Symbol Type › Dynamic Symbol): an instance of a dynamic
//! symbol keeps appearance changes of its own to objects in the symbol's art, while the art stays
//! the symbol's. Editing the symbol reshapes every instance and each keeps its changes; Reset drops
//! them. The changes are stored on the instance ([`crate::node::NodeExtras::symbol_overrides`]) and
//! applied wherever an instance is drawn or exported ([`dynamic_art`]), and an instance's fill
//! stains the art after them ([`instance_art`]).

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use vectorcraft_color::{BlendMode, Color, Paint};

use crate::{AppearanceItem, Node, NodeKind};

/// Deepest object an override may name: groups nested this deep in the symbol's art.
pub const MAX_PATH_DEPTH: usize = 64;

/// One instance's appearance changes to one object of its dynamic symbol's art.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SymbolOverride {
    /// The object: child indices (paint order) from the art's root down through its groups; empty
    /// for the root itself.
    #[serde(deserialize_with = "short_path")]
    pub path: Vec<u32>,
    /// The object's (top) fill paint; type takes it as its characters' fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Paint>,
    /// The object's (top) stroke paint; type takes it as its characters' stroke.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Paint>,
    /// The object's opacity, 0..1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    /// The object's blending mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendMode>,
}

impl SymbolOverride {
    /// Does this override change nothing?
    pub fn is_empty(&self) -> bool {
        self.fill.is_none() && self.stroke.is_none() && self.opacity.is_none() && self.blend.is_none()
    }

    /// Put this override's changes on object `n`.
    fn apply(&self, n: &mut Node, plate_stroke: Option<&Paint>) {
        if let NodeKind::Text(t) = &mut n.kind {
            for r in &mut t.runs {
                if let Some(p) = &self.fill {
                    r.style.fill = p.clone();
                }
                if let Some(p) = &self.stroke {
                    // A painted stroke on characters without a weight gets 1 pt, as a path's does.
                    if !p.is_none() && r.style.stroke_width == 0.0 {
                        r.style.stroke_width = 1.0;
                    }
                    r.style.stroke = p.clone();
                }
            }
        } else {
            if let Some(p) = &self.fill {
                n.appearance.set_fill(p.clone());
            }
            if let Some(p) = &self.stroke {
                // A stroke without paint has no weight; painting it gives it 1 pt.
                if !p.is_none()
                    && let Some(s) = n.appearance.stroke_mut()
                    && s.paint.is_none()
                    && s.width == 0.0
                {
                    s.width = 1.0;
                }
                n.appearance.set_stroke(p.clone());
                if let Some(stroke) = n.appearance.stroke_mut().filter(|stroke| stroke.brush.is_some()) {
                    stroke.plate_source = plate_stroke.cloned().map(Box::new);
                }
            }
        }
        if let Some(o) = self.opacity.filter(|o| o.is_finite()) {
            n.opacity = o.clamp(0.0, 1.0);
        }
        if let Some(b) = self.blend {
            n.blend = b;
        }
    }
}

/// Can Direct Selection select `n`, an object of a dynamic symbol's art, and change its fill and
/// stroke for one instance? Paths, compound paths and type can; groups, images and every other
/// object cannot.
pub fn takes_part_paint(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_))
}

/// An override's path read from a file: at most [`MAX_PATH_DEPTH`] indices, so a compressed file
/// of one endless path stays small once read.
fn short_path<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u32>, D::Error> {
    struct Path;
    impl<'de> serde::de::Visitor<'de> for Path {
        type Value = Vec<u32>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list of child indices")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u32>, A::Error> {
            let mut out = Vec::new();
            while let Some(i) = seq.next_element::<u32>()? {
                if out.len() == MAX_PATH_DEPTH {
                    return Err(serde::de::Error::custom(format!("a symbol override path is deeper than {MAX_PATH_DEPTH}")));
                }
                out.push(i);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(Path)
}

/// The children a path steps through: a group's (clip groups included) or a layer's.
fn groups_children(n: &Node) -> Option<&Vec<Arc<Node>>> {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }).then(|| n.children()).flatten()
}

/// The object `path` names in symbol art `art`, if there is one.
pub fn part<'a>(art: &'a Node, path: &[u32]) -> Option<&'a Node> {
    if path.len() > MAX_PATH_DEPTH {
        return None;
    }
    path.iter().try_fold(art, |n, &i| groups_children(n)?.get(i as usize).map(|c| &**c))
}

/// [`part`], to change (the nodes on the way are copied when shared).
fn part_mut<'a>(art: &'a mut Node, path: &[u32]) -> Option<&'a mut Node> {
    let Some((&i, rest)) = path.split_first() else { return Some(art) };
    if !matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return None;
    }
    let c = art.children_mut()?.get_mut(i as usize)?;
    part_mut(Arc::make_mut(c), rest)
}

/// Put `overrides` on symbol art `art`; an override naming no object of it is left out.
pub fn apply(art: &mut Node, overrides: &[SymbolOverride]) {
    apply_with_plate_strokes(art, overrides, &[]);
}

fn apply_with_plate_strokes(art: &mut Node, overrides: &[SymbolOverride], plate_strokes: &[Option<Paint>]) {
    for (i, o) in overrides.iter().enumerate().filter(|(_, o)| o.path.len() <= MAX_PATH_DEPTH) {
        if let Some(n) = part_mut(art, &o.path) {
            o.apply(n, plate_strokes.get(i).and_then(Option::as_ref));
        }
    }
}

/// Symbol art `art` as instance `inst` shows it: a copy with the instance's overrides applied.
pub fn dynamic_art(art: &Node, inst: &Node) -> Node {
    let mut a = art.clone();
    let extras = inst.extras();
    apply_with_plate_strokes(&mut a, &extras.symbol_overrides, extras.plate_override_strokes.as_deref().unwrap_or_default());
    a
}

thread_local! {
    static TRACK_INKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Retain the source inks of generated paints during `run`, including stains, mesh patches,
/// brush colorization and geometry baking. Attribution travels with each appearance paint, is not saved,
/// and does not change its color or swatch link. Nested scopes and unwinding restore the caller.
pub fn with_source_inks<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            TRACK_INKS.with(|slot| slot.set(self.0));
        }
    }
    let _restore = Restore(TRACK_INKS.with(|slot| slot.replace(true)));
    run()
}

/// Allocate attribution only in an export diagnostic scope. Generated copies can share it.
pub fn source_inks(make: impl FnOnce() -> Vec<(Color, Option<String>)>) -> crate::PaintSources {
    TRACK_INKS.with(std::cell::Cell::get).then(|| Arc::new(make()))
}

/// Sources for a solid paint while export diagnostics are active, retaining any earlier
/// attribution. Non-solid paints and ordinary drawing need no additional allocation.
pub fn paint_sources(paint: &Paint, sources: &crate::PaintSources) -> crate::PaintSources {
    if sources.is_some() {
        return sources.clone();
    }
    if TRACK_INKS.with(std::cell::Cell::get)
        && let Paint::Solid { color, swatch, .. } = paint
    {
        return Some(Arc::new(vec![(*color, swatch.clone())]));
    }
    None
}

fn mixed_sources(
    source: &Paint,
    sources: &crate::PaintSources,
    stain: &Paint,
    stain_sources: &crate::PaintSources,
    amount: f32,
) -> crate::PaintSources {
    if !TRACK_INKS.with(std::cell::Cell::get) {
        return None;
    }
    let inks = |paint: &Paint, sources: &crate::PaintSources| {
        sources.as_deref().cloned().unwrap_or_else(|| match paint {
            Paint::Solid { color, swatch, .. } => vec![(*color, swatch.clone())],
            _ => Vec::new(),
        })
    };
    let mut result = inks(stain, stain_sources);
    if amount < 1.0 {
        result.extend(inks(source, sources));
    }
    Some(Arc::new(result))
}

/// Mix every solid paint under `n` towards `color` by `amount` (0..1): the Symbol Stainer.
pub fn tint_node(n: &mut Node, color: &Color, amount: f32) {
    tint_node_paint(n, &Paint::solid(*color), &None, amount, None);
}

fn tint_node_paint(n: &mut Node, stain: &Paint, stain_sources: &crate::PaintSources, amount: f32, plate_stain: Option<Color>) {
    let Some(color) = stain.color() else { return };
    let amount = amount.clamp(0.0, 1.0);
    let mix = |p: &mut Paint, sources: &mut crate::PaintSources| {
        if let Paint::Solid { color: c, .. } = p {
            let mixed = Paint::solid(c.lerp(&color, amount));
            *sources = mixed_sources(p, sources, stain, stain_sources, amount);
            *p = mixed;
        }
    };
    let mix_plate = |p: &mut Paint| {
        if let Some(stain) = plate_stain
            && let Some(color) = p.color()
        {
            *p = Paint::solid(color.lerp(&stain, amount));
        }
    };
    for it in &mut n.appearance.items {
        match it {
            AppearanceItem::Fill(f) => mix(&mut f.paint, &mut f.source_inks),
            AppearanceItem::Stroke(s) => {
                s.plate_source.as_deref_mut().into_iter().for_each(mix_plate);
                mix(&mut s.paint, &mut s.source_inks);
            }
        }
    }
    n.extras_if_any().and_then(|extras| extras.plate_stain.as_deref_mut()).into_iter().for_each(mix_plate);
    if let NodeKind::Text(t) = &mut n.kind {
        for r in &mut t.runs {
            mix(&mut r.style.fill, &mut r.style.fill_source_inks);
            mix(&mut r.style.stroke, &mut r.style.stroke_source_inks);
        }
    }
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut() {
            tint_node_paint(Arc::make_mut(c), stain, stain_sources, amount, plate_stain);
        }
    }
}

/// The stain instance `inst` puts on its symbol's art: its visible fill color and that fill's
/// opacity (how far the art mixes towards it). `None` for an unstained instance, including one
/// whose fill has an opacity of 0, so its art keeps its paints and their swatch links.
pub fn stain(inst: &Node) -> Option<(Color, f32)> {
    let f = inst.appearance.fill().filter(|f| f.visible && f.opacity > 0.0)?;
    Some((f.paint.color()?, f.opacity))
}

/// Whether an instance can change any of its definition's paints.
pub fn repaints(inst: &Node) -> bool {
    matches!(inst.kind, NodeKind::SymbolInstance { .. })
        && (inst.extras().symbol_overrides.iter().any(|o| o.fill.is_some() || o.stroke.is_some()) || stain(inst).is_some())
}

/// A symbol's art for instance `inst`, as the canvas draws it: with the instance's own appearance
/// changes to it ([`dynamic_art`]), stained by the instance's fill ([`stain`]). Generated
/// Repeater colors then replace visible paints, including gradients, as direct copies do.
pub fn instance_art(art: &Node, inst: &Node) -> Node {
    let mut a = dynamic_art(art, inst);
    if let Some((stain, amount)) = stain(inst)
        && let Some(fill) = inst.appearance.fill()
    {
        let source_stain = inst.extras().plate_stain.as_deref().and_then(Paint::color).unwrap_or(stain);
        tint_node_paint(&mut a, &fill.paint, &fill.source_inks, amount, Some(source_stain));
    }
    if let Some(color) = inst.extras().repeater_color.as_deref() {
        // On a print plate, brushed strokes keep the sampled paint from before the plate separated it.
        let plate = inst.extras().plate_repeater_color.as_deref().unwrap_or(color);
        crate::pattern::color_repeat_copy_for_plate(&mut a, color, plate);
    }
    a
}

/// Keep the overrides that name an object of `art` (a symbol's new art), dropping the rest.
pub fn retain_parts(overrides: &mut Vec<SymbolOverride>, art: &Node) {
    overrides.retain(|o| part(art, &o.path).is_some());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Appearance, NodeId};
    use craft_geom::{Rect, shapes};

    #[test]
    fn enclosing_stain_updates_nested_brush_plate_stain() {
        let stain = |id, paint, retained, opacity| {
            let mut n = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Brush".into(), xf: craft_geom::Affine::IDENTITY });
            n.appearance.set_fill(Paint::solid(paint));
            n.appearance.fill_mut().unwrap().opacity = opacity;
            n.extras_mut().plate_stain = Some(Box::new(Paint::solid(retained)));
            n
        };
        let inner = stain(2, Color::WHITE, Color::BLACK, 1.0);
        let mut stroke = crate::StrokeLayer::new(Paint::solid(Color::WHITE), 1.0);
        stroke.brush = Some("Pen".into());
        stroke.plate_source = Some(Box::new(Paint::solid(Color::BLACK)));
        let mut path = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        path.appearance.items.push(AppearanceItem::Stroke(stroke));

        for (opacity, expected) in [(1.0, Color::WHITE), (0.0, Color::BLACK)] {
            let outer = stain(1, Color::WHITE, Color::WHITE, opacity);
            let nested = instance_art(&inner, &outer);
            let art = instance_art(&path, &nested);
            assert_eq!(art.appearance.stroke().unwrap().plate_source.as_deref(), Some(&Paint::solid(expected)));
        }
        assert_eq!(inner.extras().plate_stain.as_deref(), Some(&Paint::solid(Color::BLACK)));
    }

    fn square(id: u64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()))
    }

    fn art() -> Node {
        let inner = Node::group(NodeId(3), vec![square(4), square(5)]);
        Node::group(NodeId(1), vec![square(2), Arc::new(inner)])
    }

    #[test]
    fn stain_sources_follow_paints_without_changing_or_serializing_them() {
        let mut inst = (*square(90)).clone();
        inst.appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb8(0, 0, 255));
        inst.appearance.fill_mut().unwrap().opacity = 0.5;
        let mut leaf = (*square(91)).clone();
        leaf.appearance.fill_mut().unwrap().paint = Paint::solid(Color::cmyk(0.8, 0.1, 0.4, 0.0));
        let ordinary = instance_art(&leaf, &inst);
        assert!(ordinary.appearance.fill().unwrap().source_inks.is_none());
        let tracked = with_source_inks(|| {
            let nested = with_source_inks(|| instance_art(&leaf, &inst));
            assert!(nested.appearance.fill().unwrap().source_inks.is_some());
            instance_art(&leaf, &inst)
        });
        assert!(tracked.appearance.fill().unwrap().source_inks.as_ref().unwrap().iter().any(|(c, _)| matches!(c, Color::Cmyk { .. })));
        assert_eq!(tracked.appearance.fill_paint(), ordinary.appearance.fill_paint());
        assert_eq!(serde_json::to_value(&*tracked.appearance).unwrap(), serde_json::to_value(&*ordinary.appearance).unwrap());
        assert!(instance_art(&leaf, &inst).appearance.fill().unwrap().source_inks.is_none());
        let failed = std::panic::catch_unwind(|| with_source_inks(|| panic!("end export")));
        assert!(failed.is_err());
        assert!(instance_art(&leaf, &inst).appearance.fill().unwrap().source_inks.is_none());
    }

    #[test]
    fn paths_name_objects_through_groups_only() {
        let a = art();
        assert_eq!(part(&a, &[]).map(|n| n.id), Some(NodeId(1)));
        assert_eq!(part(&a, &[1, 0]).map(|n| n.id), Some(NodeId(4)));
        assert!(part(&a, &[2]).is_none());
        assert!(part(&a, &[0, 0]).is_none(), "a path has no children");
        assert!(part(&a, &[0; MAX_PATH_DEPTH + 1]).is_none());
    }

    #[test]
    fn overrides_paint_their_object_and_skip_missing_ones() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let o = vec![
            SymbolOverride { path: vec![1, 1], fill: Some(red.clone()), opacity: Some(0.5), ..Default::default() },
            SymbolOverride { path: vec![9], fill: Some(red.clone()), ..Default::default() },
        ];
        let mut a = art();
        apply(&mut a, &o);
        let n = part(&a, &[1, 1]).unwrap();
        assert_eq!(n.appearance.fill_paint(), red);
        assert_eq!(n.opacity, 0.5);
        assert_eq!(part(&a, &[1, 0]).unwrap().appearance.fill_paint(), Paint::solid(Color::WHITE), "its sibling keeps the symbol's look");
        let mut kept = o;
        retain_parts(&mut kept, &a);
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn a_stroke_on_type_without_a_weight_gets_one_point() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let style = crate::CharStyle { stroke: Paint::None, stroke_width: 0.0, ..crate::CharStyle::default() };
        let text = Node::new(NodeId(2), NodeKind::Text(Box::new(crate::TextObject::point(craft_geom::Point::ZERO, "Hi", style))));
        let mut a = Node::group(NodeId(1), vec![Arc::new(text)]);
        apply(&mut a, &[SymbolOverride { path: vec![0], stroke: Some(red.clone()), ..Default::default() }]);
        let Some(NodeKind::Text(t)) = part(&a, &[0]).map(|n| &n.kind) else { panic!("type") };
        assert_eq!(t.runs.len(), 1);
        assert!(t.runs.iter().all(|r| r.style.stroke == red && r.style.stroke_width == 1.0), "the stroke draws at 1 pt");

        // A path whose stroke has neither paint nor weight gets 1 pt too.
        let mut ap = Appearance::default_art();
        if let Some(s) = ap.stroke_mut() {
            (s.paint, s.width) = (Paint::None, 0.0);
        }
        let path = Node::path(NodeId(3), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), ap);
        let mut a = Node::group(NodeId(1), vec![Arc::new(path)]);
        apply(&mut a, &[SymbolOverride { path: vec![0], stroke: Some(red.clone()), ..Default::default() }]);
        assert_eq!(part(&a, &[0]).unwrap().appearance.stroke_width(), 1.0);
    }

    #[test]
    fn a_path_deeper_than_the_cap_does_not_read() {
        let deep = format!("{{\"path\":{:?}}}", vec![0; MAX_PATH_DEPTH + 1]);
        assert!(serde_json::from_str::<SymbolOverride>(&deep).is_err());
        let ok: SymbolOverride = serde_json::from_str("{\"path\":[1,0],\"opacity\":0.25}").unwrap();
        assert_eq!(ok, SymbolOverride { path: vec![1, 0], opacity: Some(0.25), ..Default::default() });
    }
}
