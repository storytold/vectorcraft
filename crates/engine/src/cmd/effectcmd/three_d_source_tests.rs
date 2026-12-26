#![allow(clippy::unwrap_used, clippy::panic)]
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::Session;

const TYPES: [&str; 6] = ["threeD.extrude", "threeD.classicExtrude", "threeD.inflate", "threeD.rotate", "threeD.classicRotate", "threeD.revolve"];

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

fn select(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

/// A clipping group, a blend, a symbol instance, an envelope, a repeat, a Repeater, a gradient mesh
/// and an Intertwine, each made through its command.
fn sources(s: &mut Session) -> Vec<(&'static str, NodeId)> {
    let art = rect(s, 20.0, 20.0, 60.0, 60.0);
    let clip = rect(s, 40.0, 10.0, 20.0, 80.0);
    select(s, &[art, clip]);
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let clipped = s.doc().unwrap().selection.objects[0];
    let a = rect(s, 120.0, 20.0, 20.0, 20.0);
    let b = rect(s, 200.0, 60.0, 30.0, 30.0);
    select(s, &[a, b]);
    let blend = id_of(&s.execute("object.blend.make", &json!({})).unwrap());
    let art = rect(s, 20.0, 200.0, 50.0, 40.0);
    let instance = id_of(&s.execute("symbol.new", &json!({"name": "Box", "ids": [art.0]})).unwrap());
    let art = rect(s, 120.0, 200.0, 60.0, 30.0);
    let envelope = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"ids": [art.0], "style": "arc", "bend": 40})).unwrap());
    let art = rect(s, 220.0, 200.0, 20.0, 20.0);
    let repeat = id_of(&s.execute("object.repeat.grid", &json!({"ids": [art.0], "rows": 2, "cols": 2})).unwrap());
    let boundary = rect(s, 300.0, 200.0, 70.0, 50.0);
    let art = rect(s, 310.0, 210.0, 20.0, 10.0);
    let repeater = id_of(&s.execute("object.repeater.make", &json!({"ids": [boundary.0, art.0], "boundary": boundary.0})).unwrap());
    let mesh = rect(s, 20.0, 300.0, 60.0, 40.0);
    select(s, &[mesh]);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 2})).unwrap();
    assert!(matches!(s.doc().unwrap().doc.node(mesh).unwrap().kind, NodeKind::Mesh(_)));
    let back = rect(s, 120.0, 300.0, 50.0, 40.0);
    let front = rect(s, 150.0, 320.0, 50.0, 40.0);
    select(s, &[back, front]);
    let intertwine = id_of(&s.execute("object.intertwine.make", &json!({})).unwrap());
    s.execute("object.intertwine.arrange", &json!({"at": [160, 330]})).unwrap();
    vec![
        ("gradient mesh", mesh),
        ("Intertwine", intertwine),
        ("clipping group", clipped),
        ("blend", blend),
        ("symbol instance", instance),
        ("envelope", envelope),
        ("repeat", repeat),
        ("Repeater", repeater),
    ]
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s
}

#[test]
fn every_three_d_type_applies_to_live_objects_clipping_groups_and_symbol_instances_in_one_undo_step() {
    for id in TYPES {
        let mut s = session();
        for (what, target) in sources(&mut s) {
            select(&mut s, &[target]);
            let undo = s.doc().unwrap().history.undo.len();
            s.execute("effect.apply", &json!({"effect": id, "item": null})).unwrap_or_else(|e| panic!("{id} on a {what}: {e}"));
            assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "{id} on a {what}");
            let n = s.doc().unwrap().doc.node(target).unwrap().clone();
            assert_eq!(n.appearance.effects.iter().filter(|e| e.id == id).count(), 1, "{id} on a {what}");
            // The object stays what it is, and the effect draws its solid.
            assert!(!matches!(n.kind, NodeKind::Path { .. }), "{id} on a {what}");
            let d = &s.doc().unwrap().doc;
            let art = vectorcraft_render::effects::revolve_art_in(Some(d), &n).or_else(|| vectorcraft_render::effects::solid_art_in(Some(d), &n));
            assert!(art.is_some_and(|a| a.visual_bounds().is_some()), "{id} on a {what} draws its solid");
            // Edited through the dialog's command too.
            s.execute("effect.setParams", &json!({"index": 0, "item": null, "params": {"rotationY": 20.0}}))
                .unwrap_or_else(|e| panic!("{id} on a {what}: {e}"));
        }
    }
}

/// Expand Appearance makes a live object or a symbol instance the art its 3D effect draws, with no
/// 3D effect left to draw a second solid.
#[test]
fn expand_appearance_keeps_the_solid_of_live_objects_and_symbol_instances() {
    use vectorcraft_render::effects;
    for id in TYPES {
        let mut s = session();
        for (what, target) in sources(&mut s).into_iter().filter(|(what, _)| *what != "clipping group") {
            select(&mut s, &[target]);
            s.execute("effect.apply", &json!({"effect": id, "item": null})).unwrap_or_else(|e| panic!("{id} on a {what}: {e}"));
            let solid = {
                let d = &s.doc().unwrap().doc;
                let n = d.node(target).unwrap();
                effects::revolve_art_in(Some(d), n).or_else(|| effects::solid_art_in(Some(d), n)).unwrap()
            };
            s.execute("effect.expandAppearance", &json!({})).unwrap_or_else(|e| panic!("{id} on a {what}: {e}"));
            let n = s.doc().unwrap().doc.node(target).unwrap().clone();
            assert!(matches!(n.kind, NodeKind::Group { .. }), "{id} on a {what}: {:?}", n.kind);
            n.walk(&mut |c| assert!(!c.appearance.effects.iter().any(|e| effects::is_three_d(&e.id)), "{id} on a {what}: an effect stays"));
            let (a, b) = (n.geometric_bounds().unwrap(), solid.geometric_bounds().unwrap());
            let off = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1];
            for d in off {
                assert!(d.abs() < 1.0, "{id} on a {what}: {a:?}, drawn {b:?}");
            }
        }
    }
}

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
