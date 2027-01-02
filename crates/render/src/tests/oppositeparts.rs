//! Separate parts of one path that run in opposite directions and share pixels paint those pixels as parts
//! that run one way do.

use super::*;
use craft_geom::{FillRule, PathData};
use vectorcraft_doc::{Effect, NodeId};

/// The pixels along each side of the field that [`bars`] covers, from pixel (10, 10) on.
const FIELD: u32 = 20;

/// Two rows of bars in each pixel of the field at 72 ppi, 0.8 by 0.4 pt each. The bars of the lower row
/// run against those of the upper row with `opposite`.
fn bars(opposite: bool) -> [BezPath; 2] {
    [(0.0, false), (0.5, opposite)].map(|(down, turned)| {
        let mut row = BezPath::new();
        for i in 0..FIELD * FIELD {
            let (x, y) = (10.0 + f64::from(i % FIELD), 10.0 + down + f64::from(i / FIELD));
            let bar = Rect::new(x, y, x + 0.8, y + 0.4).to_path(0.1);
            row.extend(if turned { bar.reverse_subpaths() } else { bar });
        }
        row
    })
}

fn black() -> Paint {
    Paint::solid(Color::BLACK)
}

fn path_of(rows: &[BezPath; 2], fill: Paint) -> Node {
    let path: BezPath = rows.iter().flat_map(|row| row.iter()).collect();
    Node::path(NodeId(900), PathData::from_bezpath(&path), Appearance::basic(fill, Paint::None, 0.0))
}

fn compound_of(rows: &[BezPath; 2], rule: FillRule) -> Node {
    let part =
        |id: u64, row: &BezPath| Arc::new(Node::path(NodeId(id), PathData::from_bezpath(row), Appearance::basic(Paint::None, Paint::None, 0.0)));
    let mut compound = Node::new(NodeId(903), NodeKind::Compound { children: vec![part(901, &rows[0]), part(902, &rows[1])], rule });
    compound.appearance = Appearance::basic(black(), Paint::None, 0.0).into();
    compound
}

fn clip_by(rows: &[BezPath; 2]) -> Node {
    let mut clip = path_of(rows, Paint::None);
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let art = Node::path(NodeId(904), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(black(), Paint::None, 0.0));
    Node::new(NodeId(905), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true })
}

fn with_effect(rows: &[BezPath; 2], id: &str, params: serde_json::Value) -> Node {
    let mut n = path_of(rows, black());
    n.appearance.effects = vec![Effect { id: id.into(), params, visible: true }];
    n
}

fn drawn(n: Node, anti_alias: AntiAlias) -> Rendered {
    let mut d = Document::new(100.0, 100.0);
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, n).unwrap();
    let opts = RenderOptions { background: Some([255; 4]), anti_alias, ..Default::default() };
    Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts)
}

/// Every pixel that two bars share shows both of them, whichever way each runs: as a fill with either
/// rule, as a clip, under raster effects, and with smooth and hard edges.
#[test]
fn parts_that_run_in_opposite_directions_paint_the_pixels_they_share() {
    type Make = fn(&[BezPath; 2]) -> Node;
    let cases: [(&str, Make); _] = [
        ("a path", |rows| path_of(rows, black())),
        ("a compound path with the nonzero rule", |rows| compound_of(rows, FillRule::NonZero)),
        ("a compound path with the even-odd rule", |rows| compound_of(rows, FillRule::EvenOdd)),
        ("a clipping path", clip_by),
        ("a drop shadow", |rows| {
            let params = serde_json::json!({"x": 40, "y": 0, "blur": 0, "opacity": 100, "color": "#000000", "mode": "normal"});
            with_effect(rows, "stylize.dropShadow", params)
        }),
        ("an inner glow", |rows| {
            let params = serde_json::json!({"blur": 1, "opacity": 100, "color": "#ff0000", "mode": "normal"});
            with_effect(rows, "stylize.innerGlow", params)
        }),
    ];
    for (what, make) in cases {
        for anti_alias in [AntiAlias::Art, AntiAlias::None] {
            let one_way = drawn(make(&bars(false)), anti_alias);
            let opposite = drawn(make(&bars(true)), anti_alias);
            for i in 0..FIELD * FIELD {
                let (x, y) = (10 + i % FIELD, 10 + i / FIELD);
                let green = one_way.pixel(x, y)[1];
                assert!(green < 128, "{what}, {anti_alias:?}: the bars cover most of pixel ({x}, {y}), which has {green}");
            }
            assert_eq!(one_way.pixels.len(), opposite.pixels.len());
            // The order in which the areas are added up can round a channel to the next level, once for the
            // object and once for its effect.
            let most = one_way.pixels.iter().zip(opposite.pixels.iter()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(most <= 2, "{what}, {anti_alias:?}: a channel differs by {most}");
        }
    }
}
