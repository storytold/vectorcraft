//! How much a copy of symbol art holds besides the objects themselves.

use craft_geom::{Anchor, PathData, Point, SubPath, Vec2};
use serde::Serialize;
use vectorcraft_doc::{EnvelopeKind, MeshPoint, Node, NodeExtras, NodeId, NodeKind, ParaStyle, SymbolOverride, TextRun};

/// The bytes of saved JSON that weigh as much as an anchor. A list of one-digit numbers, the
/// densest content, takes about 16 bytes of memory for each byte saved.
const JSON_BYTES: u64 = 4;

/// What placing a copy of `art` copies, in path anchors: the anchors of all its paths, those in
/// compound paths, opacity masks, type and live objects included, and its other content by the
/// memory it takes. Every object's appearance counts, since each gets its own copy when the
/// symbol joins the document.
pub(super) fn weight(art: &Node) -> usize {
    let mut total = own(art);
    if let Some(mask) = art.extras().mask.as_deref() {
        total = total.saturating_add(weight(&mask.art));
    }
    art.children().into_iter().flatten().fold(total, |total, c| total.saturating_add(weight(c)))
}

/// About how many bytes of memory a copy of `art` takes, its objects included.
pub fn copied_bytes(art: &Node) -> u64 {
    let mut objects = 0_u64;
    art.walk(&mut |_| objects += 1);
    objects.saturating_mul(size_of::<Node>() as u64).saturating_add((weight(art) as u64).saturating_mul(size_of::<Anchor>() as u64))
}

/// The weight of object `n` without its members and opacity mask.
fn own(n: &Node) -> usize {
    kind(&n.kind)
        .saturating_add(extras(n))
        .saturating_add(n.name.as_ref().map_or(0, |name| items::<u8>(name.len())))
        .saturating_add(json(&n.appearance))
}

fn kind(kind: &NodeKind) -> usize {
    let parts = match kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } | NodeKind::Intertwine { .. } | NodeKind::RulerGuide { .. } => {
            [0; 3]
        }
        NodeKind::Path { path: p, live, .. } => [path(p), live.as_ref().map_or(0, json), 0],
        NodeKind::Text(t) => [items::<TextRun>(t.runs.len()), items::<ParaStyle>(t.paras.len()), json(t)],
        NodeKind::Image(im) => [json(im), 0, 0],
        NodeKind::SymbolInstance { symbol, .. } => [items::<u8>(symbol.len()), 0, 0],
        NodeKind::Blend { spec, .. } => {
            let lists = items::<u32>(spec.key_anchors.len()).saturating_add(items::<Option<u32>>(spec.starts.len()));
            [spec.spine.as_ref().map_or(0, path), lists, json(&spec.matches)]
        }
        NodeKind::Envelope { kind, .. } => match &**kind {
            EnvelopeKind::Warp { style, .. } => [items::<u8>(style.len()), 0, 0],
            EnvelopeKind::Mesh { points, handles, .. } => [items::<Point>(points.len()), items::<[Vec2; 4]>(handles.len()), 0],
            EnvelopeKind::TopObject { path: p, .. } => [path(p), 0, 0],
        },
        NodeKind::Mesh(m) => {
            let names = m.points.iter().filter_map(|p| p.swatch.as_ref()).fold(0_usize, |sum, s| sum.saturating_add(s.len()));
            [items::<MeshPoint>(m.points.len()), items::<u8>(names), 0]
        }
        NodeKind::Repeat(r) => [json(&r.kind), 0, 0],
        NodeKind::PlacedDocument(p) => [json(p), 0, 0],
    };
    parts.into_iter().fold(0, usize::saturating_add)
}

/// The weight of the rarely set parts of `n` without its opacity mask.
fn extras(n: &Node) -> usize {
    let e = n.extras();
    // test-lint: allow default-extras the axes of the ports have a weight too
    if *e == NodeExtras::default() {
        return 0;
    }
    let mut other = Node::new(NodeId(0), NodeKind::Group { children: vec![], clip: false });
    let plain = saved_len(&other);
    // The areas weigh as paths, the parameters as JSON, and the rest by what it adds to a saved object.
    let mut total = e.intertwine.iter().map(|p| &**p).chain(&e.intertwine_tiers).fold(0_usize, |sum, p| sum.saturating_add(path(p)));
    if let Some(g) = &e.generated {
        total = total.saturating_add(json(&(&g.plugin, &g.name, &g.params)));
    }
    let mut rest = e.clone();
    (rest.mask, rest.intertwine, rest.intertwine_tiers, rest.generated) = (None, None, vec![], None);
    *other.extras_mut() = rest;
    let added = saved_len(&other).saturating_sub(plain);
    total.saturating_add(items::<SymbolOverride>(e.symbol_overrides.len())).saturating_add(in_anchors(added, JSON_BYTES))
}

fn path(p: &PathData) -> usize {
    p.anchor_count().saturating_add(items::<SubPath>(p.subpaths.len()))
}

/// The weight of `n` items of type `T`, by their size in memory.
fn items<T>(n: usize) -> usize {
    in_anchors((n as u64).saturating_mul(size_of::<T>() as u64), size_of::<Anchor>() as u64)
}

fn json(v: &impl Serialize) -> usize {
    in_anchors(saved_len(v), JSON_BYTES)
}

fn in_anchors(bytes: u64, anchor: u64) -> usize {
    usize::try_from(bytes.div_ceil(anchor)).unwrap_or(usize::MAX)
}

/// The length of `v` as JSON.
fn saved_len(v: &impl Serialize) -> u64 {
    struct Length(u64);
    impl std::io::Write for Length {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self.0.saturating_add(buf.len() as u64);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut length = Length(0);
    match serde_json::to_writer(&mut length, v) {
        Ok(()) => length.0,
        // Content that can't be measured counts as past any limit.
        Err(_) => u64::MAX,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{FillRule, Rect, shapes};
    use vectorcraft_color::{Color, GradientPaint, Paint};
    use vectorcraft_doc::{Appearance, GradientMesh, OpacityMask, TextObject};

    use super::*;

    /// A path of `n` squares.
    fn squares(n: usize) -> PathData {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        PathData::new((0..n).flat_map(|_| square.subpaths.clone()).collect())
    }

    fn node(kind: NodeKind) -> Node {
        Node::new(NodeId(1), kind)
    }

    /// Anchors count wherever art holds a path, and type, mesh points and object data count too.
    #[test]
    fn a_copy_weighs_the_content_of_its_objects() {
        let plain = Node::path(NodeId(1), squares(50), Appearance::default());
        let default_appearance_weight = json(&plain.appearance);
        // Four anchors for each square, and the list of squares by its size in memory.
        assert_eq!(weight(&plain), 200 + items::<SubPath>(50) + default_appearance_weight);

        let mut masked = plain.clone();
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(plain.clone(), true)));
        let members = vec![Arc::new(plain.clone()), Arc::new(plain.clone())];
        let compound = node(NodeKind::Compound { children: members, rule: FillRule::NonZero });
        let mut area = plain.clone();
        area.extras_mut().intertwine = Some(Box::new(squares(50)));
        assert_eq!(weight(&masked), 2 * weight(&plain));
        assert_eq!(weight(&compound), 2 * weight(&plain) + json(&compound.appearance));
        assert_eq!(weight(&area), 2 * weight(&plain) - default_appearance_weight);

        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Default::default())));
        let painted = Node::path(NodeId(2), squares(1), Appearance::basic(gradient, Paint::None, 0.0));
        let unpainted = Node::path(NodeId(2), squares(1), Appearance::default());
        assert!(weight(&painted) >= weight(&unpainted) - json(&unpainted.appearance) + json(&painted.appearance));

        let label = |text: &str| node(NodeKind::Text(Box::new(TextObject::point(Point::ZERO, text, Default::default()))));
        assert!(weight(&label(&"x".repeat(4_000))) >= weight(&label("")) + 1_000);
        let point = MeshPoint::new(Point::ZERO, Color::BLACK, 1.0, [Vec2::ZERO; 4]);
        let mesh = node(NodeKind::Mesh(GradientMesh { rows: 9, cols: 9, points: vec![point; 100] }));
        assert!(weight(&mesh) >= 100);
        let mut traced = plain.clone();
        traced.extras_mut().trace = Some(Box::new(serde_json::json!(vec![0; 4_000])));
        assert!(weight(&traced) >= weight(&plain) + 2_000);
    }
}
