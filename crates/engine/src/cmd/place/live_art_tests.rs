use std::collections::HashSet;
use std::sync::Arc;

use vectorcraft_doc::{
    Document, EnvelopeKind, GraphDesign, GraphSpec, ImageBlob, LinkInfo, Node, NodeId, NodeKind, OpacityMask, PageBox, PlacedDocument,
};
use vectorcraft_flatten::testing::with_placed_art;

/// Object `id`: the file stored under `key`.
fn file(id: u64, key: &str) -> Node {
    let file = PlacedDocument {
        link: LinkInfo::new(format!("{key}.vectorcraft")),
        key: key.into(),
        bounding: false,
        page_box: PageBox::Crop,
        width: 10.0,
        height: 10.0,
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(file)))
}

fn envelope(content: Node) -> Node {
    let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
    let kind = NodeKind::Envelope {
        content: vec![Arc::new(content)],
        kind: Box::new(warp),
        fidelity: 100.0,
        editing: false,
        options: Default::default(),
        frame: Box::new(craft_geom::Affine::IDENTITY),
    };
    Node::new(NodeId(100), kind)
}

/// The design of one file does not come in under the name that a graph of a file before it
/// gives for a design it lacks. A file after it lets go of that name.
#[test]
fn the_design_of_a_file_does_not_draw_the_graphs_of_another() {
    // Sets the reader of placed files.
    let _session = crate::Session::new();
    let square = |id: u64| Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)), Default::default());
    let bytes = |design: bool| {
        let mut d = Document::new(10.0, 10.0);
        if design {
            d.graph_designs.push(GraphDesign { name: "Coin".into(), art: Arc::new(square(900)) });
        }
        let mut graph = Node::group(NodeId(200), vec![Arc::new(square(201))]);
        graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: vec![Some("Coin".into())], ..Default::default() }));
        d.insert(d.default_layer(), 0, graph).unwrap();
        vectorcraft_format::save_file(&d)
    };
    for (first, design) in [(false, "Coin 2"), (true, "Coin")] {
        let mut d = Document::new(10.0, 10.0);
        let keys = [("graphs-of-another-a", first), ("graphs-of-another-b", !first)];
        for (key, design) in keys {
            d.images.insert(key.into(), ImageBlob::new("application/json", bytes(design)));
        }
        let both = Node::group(NodeId(101), vec![Arc::new(file(102, keys[0].0)), Arc::new(file(103, keys[1].0))]);
        let live = envelope(both);
        d.insert(d.default_layer(), 0, live.clone()).unwrap();
        let shown = with_placed_art(&d, &live, &HashSet::new(), "object.envelope.expand").unwrap().unwrap();
        let names: Vec<_> = shown.graph_designs.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, [design], "the file with the design is first: {first}");
    }
}

/// The files in an envelope's own opacity mask, which stays live when the envelope expands,
/// are left out; those in its content are not. The document holds no copy or preview of the file
/// here, so reading it is an error.
#[test]
fn the_files_in_an_envelopes_own_mask_are_left_out() {
    let placed = |id: u64| file(id, "card");
    let mut d = Document::new(10.0, 10.0);
    d.insert(d.default_layer(), 0, placed(101)).unwrap();
    let art = |n: &Node| with_placed_art(&d, n, &HashSet::new(), "object.envelope.expand");

    let mut masked = envelope(Node::group(NodeId(102), vec![]));
    masked.extras_mut().mask = Some(Box::new(OpacityMask::new(placed(103), true)));
    assert!(art(&masked).unwrap().is_none());
    let error = art(&envelope(placed(104))).unwrap_err().to_string();
    assert!(error.contains("card.vectorcraft and its preview can't be read"), "{error}");
    // The mask of an object in the envelope can keep the placed document as it is.
    let mut content = Node::group(NodeId(105), vec![]);
    content.extras_mut().mask = Some(Box::new(OpacityMask::new(placed(106), false)));
    assert!(art(&envelope(content)).unwrap().is_some());
}
