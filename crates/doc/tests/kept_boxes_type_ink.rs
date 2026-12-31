//! The boxes of symbol art and of Repeats that turn other Repeats, kept from one measurement to the
//! next, are measured again when what envelopes measure type by changes, such as the installed fonts.
//! The registered measure is shared by the whole process, so this test has a file of its own.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use craft_geom::{Affine, Homography, Point, Rect};
use vectorcraft_doc::live::{EnvelopeOptions, set_type_ink};
use vectorcraft_doc::{CharStyle, Document, EnvelopeKind, Node, NodeKind, RepeatKind, RepeatSpec, Symbol, TextObject};

/// The number that stands for the installed fonts.
static FONTS: AtomicU64 = AtomicU64::new(0);

fn fonts() -> u64 {
    FONTS.load(Ordering::SeqCst)
}

/// A measure that makes all type twice as large once [`FONTS`] is not 0.
fn ink(_: &TextObject, _: Affine, _: Option<(Homography, Affine)>) -> Option<Rect> {
    let size = if fonts() == 0 { 1.0 } else { 2.0 };
    Some(Rect::new(0.0, 0.0, 40.0 * size, 30.0 * size))
}

/// Type in an arc warp.
fn warped_type(d: &mut Document) -> Node {
    let text = TextObject::point(Point::ZERO, "Type", CharStyle::default());
    let content = vec![Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(text))))];
    let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content,
        kind: Box::new(kind),
        fidelity: 50.0,
        editing: false,
        options: EnvelopeOptions::NEW,
        frame: Box::new(Affine::IDENTITY),
    };
    Node::new(d.alloc_id(), envelope)
}

/// A Mirror Repeat of a row of three copies of `source`, which the reflected copy lays out again.
fn mirrored_row(d: &mut Document, source: Node) -> Node {
    let mut row = RepeatSpec::grid(vec![Arc::new(source)], 0.0, 0.0);
    let RepeatKind::Grid { rows, .. } = &mut row.kind else { panic!("expected a grid") };
    *rows = 1;
    let row = Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(row)));
    Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::mirror(vec![row], 90.0, 40.0)))
}

#[test]
fn kept_boxes_are_measured_again_when_the_type_measure_changes() {
    set_type_ink(ink, fonts);
    let mut d = Document::new(400.0, 400.0);
    let layer = d.layers.first().map(|l| l.id);
    let art = Arc::new(warped_type(&mut d));
    d.symbols.push(Symbol { name: "Warped".into(), art, dynamic: false });
    let instance = |d: &mut Document| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Warped".into(), xf: Affine::IDENTITY });
    let alone = instance(&mut d);
    let source = instance(&mut d);
    let of_instances = mirrored_row(&mut d, source);
    let source = warped_type(&mut d);
    let of_type = mirrored_row(&mut d, source);
    for mut n in [alone, of_instances, of_type] {
        n.extras_mut().slice = Some(Box::default());
        d.insert(layer, usize::MAX, n).unwrap();
    }

    // The boxes of object slices come from the kept measurements.
    let before = d.object_slices();
    assert_eq!(before.len(), 3);
    assert_eq!(d.object_slices(), before);

    FONTS.store(1, Ordering::SeqCst);
    let after = d.object_slices();
    for ((id, now), (_, was)) in after.iter().zip(&before) {
        let fresh = d.node(*id).unwrap().visual_bounds_with(&d.symbol_boxes()).unwrap();
        assert_ne!(fresh, *was, "{id:?}: the larger type moves the box");
        assert_eq!(*now, fresh, "{id:?}: the box kept from before the change");
    }
}
