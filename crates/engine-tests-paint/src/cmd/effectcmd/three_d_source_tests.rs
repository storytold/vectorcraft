#![allow(clippy::unwrap_used, clippy::panic)]

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

include!("../../../../engine/src/tests/support/cmd/effectcmd/three_d_source_tests.rs");

/// The translucent solids of a blend show through each other, though a new blend is a knockout
/// group, and still do after Expand Appearance.
#[test]
fn expand_appearance_keeps_a_blends_translucent_solids_from_knocking_each_other_out() {
    use vectorcraft_doc::Knockout;
    let mut s = session();
    let a = rect(&mut s, 60.0, 60.0, 80.0, 80.0);
    let b = rect(&mut s, 100.0, 100.0, 80.0, 80.0);
    select(&mut s, &[a, b]);
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let blend = id_of(&s.execute("object.blend.make", &json!({"steps": 1})).unwrap());
    select(&mut s, &[blend]);
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(blend).unwrap().knockout, Knockout::On);
    let draw =
        |s: &Session| vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 400, 400, craft_geom::Affine::IDENTITY, &Default::default());
    let before = draw(&s).pixels;
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let n = s.doc().unwrap().doc.node(blend).unwrap();
    assert!(matches!(n.kind, NodeKind::Group { .. }), "{:?}", n.kind);
    assert_eq!(n.knockout, Knockout::Off);
    let after = draw(&s).pixels;
    assert_eq!(before.len(), after.len());
    let apart = before.iter().zip(&after).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(apart.is_some_and(|d| d <= 2), "Expand Appearance changes the drawing by {apart:?}");
}

#[test]
fn a_group_holding_an_image_refuses_every_three_d_type_and_names_image_trace() {
    let mut s = session();
    let a = rect(&mut s, 20.0, 20.0, 60.0, 60.0);
    let image = s
        .edit("Place", |d, _| {
            let id = d.alloc_id();
            let img = vectorcraft_doc::ImageObject {
                key: "k".into(),
                width: 4,
                height: 4,
                xf: craft_geom::Affine::translate((100.0, 100.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let (parent, index, _) = d.position(a).unwrap();
            d.insert(parent, index + 1, vectorcraft_doc::Node::new(id, NodeKind::Image(Box::new(img))))?;
            Ok(id)
        })
        .unwrap();
    select(&mut s, &[a, image]);
    s.execute("object.group", &json!({})).unwrap();
    for target in [image, s.doc().unwrap().selection.objects[0]] {
        select(&mut s, &[target]);
        for id in TYPES {
            let before = s.doc().unwrap().doc.clone();
            let err = s.execute("effect.apply", &json!({"effect": id, "item": null})).unwrap_err().to_string();
            assert!(err.contains("Object › Image Trace › Make"), "{id}: {err}");
            assert_eq!(s.doc().unwrap().doc, before, "{id}: nothing changed");
        }
    }
}
