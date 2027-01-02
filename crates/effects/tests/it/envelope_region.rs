//! Type in an envelope, for the tests of the regions such an envelope clips to.

use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, Point, Rect, Shape};
use vectorcraft_doc::live::EnvelopeOptions;
use vectorcraft_doc::{CharStyle, EnvelopeKind, Node, NodeId, NodeKind, TextObject};
use vectorcraft_text::test_fonts::{HEIGHT_FAMILY, height_font};

/// "Type" at 48 pt in an arc warp, set in a face the test adds, so its glyphs draw on a computer
/// without craft-fonts or system fonts.
fn warped_type() -> Node {
    let style = CharStyle { font_family: HEIGHT_FAMILY.into(), size: 48.0, ..Default::default() };
    let text = Node::new(NodeId(1), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 60.0), "Type", style))));
    let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(text)],
        kind: Box::new(arc),
        fidelity: 50.0,
        editing: false,
        options: EnvelopeOptions::NEW,
        frame: Box::new(Affine::IDENTITY),
    };
    Node::new(NodeId(2), envelope)
}

/// `region` of the clipping path that `clip` makes of warped type gives the same box before and after
/// type's measure is registered. Nothing in the process can have registered it before this runs.
pub fn same_before_and_after_the_measure(clip: impl Fn(Node) -> Node, region: impl Fn(&Node) -> Option<(BezPath, FillRule)>) {
    assert!(vectorcraft_text::FontDb::global().add_font(height_font(true).unwrap()) > 0, "the test face loads");
    let region_box = || -> Rect { region(&clip(warped_type())).expect("a region").0.bounding_box() };
    let first = region_box();
    assert!(first.area() > 0.0, "the type clips to an area: {first:?}");
    vectorcraft_text::register_envelope_ink();
    let registered = region_box();
    let edges = [first.x0 - registered.x0, first.y0 - registered.y0, first.x1 - registered.x1, first.y1 - registered.y1];
    assert!(edges.iter().all(|off| off.abs() < 1e-6), "the first region {first:?} is not the one with the measure, {registered:?}");
}
