//! Live blends, envelopes and gradient meshes, driven through `Session::execute`.

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::live::PreserveShape;
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

include!("support/live.rs");

/// Envelope Options refuses a fidelity, bend or distortion given as text, for the selected
/// envelope and for the options new envelopes get, and changes neither.
#[test]
fn envelope_options_refuse_a_number_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    let (before, n) = (node(&s, e), undo_len(&s));
    let mut calls = vec![("fidelity", json!({"fidelity": "80", "antiAlias": false}))];
    calls.extend(warp_numbers_as_text());
    for (key, p) in &calls {
        refuses_non_number(&mut s, "object.envelope.options", p, key);
    }
    assert_eq!((node(&s, e), undo_len(&s)), (before, n), "nothing changed");
    s.execute("select.none", &json!({})).unwrap();
    for (key, p) in &calls {
        refuses_non_number(&mut s, "object.envelope.options", p, key);
    }
    assert_eq!(s.envelope_defaults, None, "the options new envelopes get stayed");
}

/// Envelope Options refuses Anti-Alias, the three Distort options or a warp's `horizontal` given as
/// text or as another value that is not true or false, for a selected warp envelope, a selected mesh
/// envelope and the options new envelopes get, and changes none of them; so does a null. A missing
/// key keeps the current value.
#[test]
fn envelope_options_refuse_a_boolean_given_as_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let warp = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 50})).unwrap());
    let b = rect(&mut s, 400.0, 100.0, 100.0, 100.0);
    sel(&mut s, &[b]);
    let mesh = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 2, "cols": 2})).unwrap());
    let calls = [
        ("antiAlias", json!({"antiAlias": "false"})),
        ("distortAppearance", json!({"fidelity": 80, "distortAppearance": 1})),
        ("distortLinearGradients", json!({"distortLinearGradients": "true"})),
        ("distortPatternFills", json!({"distortPatternFills": [true]})),
        ("keepStrokeWeight", json!({"keepStrokeWeight": "true"})),
        ("horizontal", json!({"horizontal": "false"})),
        ("distortAppearance", json!({"distortAppearance": null})),
    ];
    for ids in [vec![warp], vec![mesh], vec![]] {
        sel(&mut s, &ids);
        let before = (node(&s, warp), node(&s, mesh), undo_len(&s));
        for (key, p) in &calls {
            refuses_non_boolean(&mut s, "object.envelope.options", p, key);
        }
        assert_eq!((node(&s, warp), node(&s, mesh), undo_len(&s)), before, "nothing changed with {ids:?} selected");
    }
    assert_eq!(s.envelope_defaults, None, "the options new envelopes get stayed");
    sel(&mut s, &[warp]);
    s.execute("object.envelope.options", &json!({"antiAlias": false})).unwrap();
    assert!(matches!(&node(&s, warp).kind, NodeKind::Envelope { options, .. } if !options.anti_alias && options.distort_appearance));
}

/// Envelope Options refuses a `preserveShape` that is not text, for the selected envelope and for
/// the options new envelopes get, and changes neither; null keeps the current value.
#[test]
fn envelope_options_refuse_a_preserve_shape_that_is_not_text() {
    let mut s = session();
    let a = text_rect(&mut s);
    sel(&mut s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 2, "cols": 2})).unwrap());
    let calls = [
        json!({"preserveShape": 1}),
        json!({"preserveShape": true, "antiAlias": false}),
        json!({"preserveShape": ["transparency"]}),
        json!({"preserveShape": null, "antiAlias": false}),
    ];
    for ids in [vec![e], vec![]] {
        sel(&mut s, &ids);
        let before = (node(&s, e), undo_len(&s));
        for p in &calls {
            refuses_with(&mut s, "object.envelope.options", p, "`preserveShape` must be a string");
        }
        assert_eq!((node(&s, e), undo_len(&s)), before, "nothing changed with {ids:?} selected");
    }
    assert_eq!(s.envelope_defaults, None, "the options new envelopes get stayed");
    sel(&mut s, &[e]);
    s.execute("object.envelope.options", &json!({"preserveShape": "transparency"})).unwrap();
    s.execute("object.envelope.options", &json!({"antiAlias": false})).unwrap();
    assert!(matches!(&node(&s, e).kind, NodeKind::Envelope { options, .. }
        if options.preserve_shape == PreserveShape::Transparency && !options.anti_alias));
}

#[test]
fn mesh_create_global_edit_samples_a_turned_peers_gradient() {
    let mut s = session();
    let a = id_of(&s.execute("path.create", &json!({"d": "M0 0L100 0L80 60L0 40Z"})).unwrap());
    let b = id_of(&s.execute("path.create", &json!({"d": "M200 0L300 0L280 60L200 40Z"})).unwrap());
    s.execute("object.rotate", &json!({"ids": [b.0], "angle": 90, "origin": [200, 0]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [b.0], "gradient": {"kind": "linear"}})).unwrap();
    let before = node(&s, b);
    let Paint::Gradient(gradient) = before.appearance.fill_paint() else { panic!("expected a gradient") };
    let bounds = before.path_data().unwrap().drawn_bounds(false).unwrap();
    let sample = crate::cmd::expand::gradient_sampler(&gradient, bounds, &s.doc().unwrap().doc);
    sel(&mut s, &[a]);
    assert_eq!(s.execute("select.globalEdit", &json!({})).unwrap()["count"], 2);
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    let placed = craft_geom::Affine::translate((200.0, 0.0)) * craft_geom::Affine::rotate(-std::f64::consts::FRAC_PI_2);
    let model = mesh_of(&s, a);
    let peer = mesh_of(&s, b);
    assert!(!model.points.is_empty());
    assert_eq!(model.points.len(), peer.points.len());
    for (model, peer) in model.points.iter().zip(peer.points) {
        assert!(peer.p.distance(placed * model.p) < 1e-6);
        let (color, opacity) = sample(peer.p);
        assert_eq!(peer.color.to_hex(), color.to_hex());
        assert!((peer.opacity - opacity).abs() < 1e-6);
    }
}
