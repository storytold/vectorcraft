use serde_json::Value;
use vectorcraft_color::Color;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::{EngineError, Session};

mod tests {
    use serde_json::json;

    use super::*;

    include!("../../../../engine/src/tests/support/cmd/live/mesh/tests.rs");

    /// Making a mesh from pixels marked as sRGB keeps their displayed color and opacity,
    /// even when the document stores RGB colors in a wider working space.
    #[test]
    fn image_mesh_preserves_display_rgb_in_working_space() {
        use vectorcraft_color::cms;

        if !crate::tests::in_own_process("cmd::live::mesh::tests::image_mesh_preserves_display_rgb_in_working_space") {
            return;
        }
        let want = [200u8, 60, 40].map(|v| f32::from(v) / 255.0);
        let png = vectorcraft_trace::Raster::from_fn(4, 4, |_, _| [200, 60, 40, 128]).encode_png();
        let png = vectorcraft_render::encode::png::with_srgb(png);
        for profile in [cms::SRGB, cms::PROPHOTO_RGB] {
            let settings = cms::ColorSettings { rgb: profile.into(), ..Default::default() };
            cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
                let mut s = Session::new();
                run(&mut s, "file.new", json!({"width": 100, "height": 100}));
                run(&mut s, "edit.assignProfile", json!({"rgb": profile}));
                run(&mut s, "file.place", json!({"name": "mesh.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false}));
                let before = s.doc().unwrap();
                let id = before.selection.objects[0];
                let n = before.doc.node(id).unwrap();
                let NodeKind::Image(im) = &n.kind else { panic!("a placed image") };
                assert!(before.doc.images[&im.key].grid_samples_with_profile(1, 1).unwrap().1.is_none(), "no profile");
                let bounds = n.geometric_bounds().unwrap();
                let undo = before.history.undo.len();
                if profile == cms::PROPHOTO_RGB {
                    let misread = Color::rgb(want[0], want[1], want[2]).to_rgb();
                    assert!(misread.iter().zip(want).any(|(a, b)| (a - b).abs() > 5.0 / 255.0));
                }
                run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 1}));
                let after = s.doc().unwrap();
                assert_eq!(after.history.undo.len(), undo + 1);
                let n = after.doc.node(id).unwrap();
                assert_eq!(n.geometric_bounds().unwrap(), bounds);
                let NodeKind::Mesh(mesh) = &n.kind else { panic!("an image mesh") };
                assert_eq!(mesh.points.len(), 4);
                for point in &mesh.points {
                    assert!((point.opacity - 128.0 / 255.0).abs() < 1e-6);
                    let shown = point.color.to_rgb();
                    assert!(shown.iter().zip(want).all(|(a, b)| (a - b).abs() <= 2.0 / 255.0), "{profile}: {shown:?} vs {want:?}");
                }
                run(&mut s, "edit.undo", json!({}));
                assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::Image(_)));
                run(&mut s, "edit.redo", json!({}));
                assert!(matches!(s.doc().unwrap().doc.node(id).unwrap().kind, NodeKind::Mesh(_)));
            });
        }
    }

    #[test]
    fn image_mesh_preserves_tagged_working_rgb() {
        if !crate::tests::in_own_process("cmd::live::mesh::tests::image_mesh_preserves_tagged_working_rgb") {
            return;
        }
        image_mesh_tagged_rgb(vectorcraft_color::cms::PROPHOTO_RGB);
    }

    #[test]
    fn image_mesh_uses_displayed_colors_of_other_rgb_profiles() {
        if !crate::tests::in_own_process("cmd::live::mesh::tests::image_mesh_uses_displayed_colors_of_other_rgb_profiles") {
            return;
        }
        image_mesh_tagged_rgb(vectorcraft_color::cms::SRGB);
        image_mesh_tagged_rgb(vectorcraft_color::cms::DISPLAY_P3);
    }

    #[test]
    fn image_mesh_averages_profiled_pixels_before_the_display_color_is_created() {
        use crate::tests::prophoto_png;
        use vectorcraft_color::cms;

        let png = prophoto_png(4, 4, |x, _| if x % 2 == 0 { [140, 75, 60, 255] } else { [20, 160, 190, 128] });
        let src = cms::icc::builtin_rgb(cms::PROPHOTO_RGB).unwrap().bytes().unwrap();
        let decoded = image::load_from_memory(&png).unwrap();
        let shown = vectorcraft_doc::source_icc::in_srgb(decoded, Some(&src)).into_rgba8();
        let [r, g, b, _] = shown.get_pixel(0, 0).0;
        let [r2, g2, b2, _] = shown.get_pixel(1, 0).0;
        let expected = [r, g, b]
            .map(f32::from)
            .into_iter()
            .zip([r2, g2, b2].map(f32::from))
            .map(|(a, b)| ((a * 255.0 + b * 128.0) / 383.0).round() / 255.0)
            .collect::<Vec<_>>();
        let settings = cms::ColorSettings { rgb: cms::SRGB.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 100, "height": 100}));
            run(&mut s, "edit.assignProfile", json!({"rgb": cms::SRGB}));
            run(&mut s, "file.place", json!({"name": "mixed.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false}));
            let id = s.doc().unwrap().selection.objects[0];
            run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 1}));
            let n = s.doc().unwrap().doc.node(id).unwrap();
            let NodeKind::Mesh(mesh) = &n.kind else { panic!("an image mesh") };
            assert_eq!(mesh.points.len(), 4);
            for point in &mesh.points {
                assert!((point.opacity - 192.0 / 255.0).abs() < 1e-6);
                let rgb = point.color.to_rgb();
                assert!(rgb.iter().zip(&expected).all(|(a, b)| (a - b).abs() <= 2.0 / 255.0), "{rgb:?} vs {expected:?}");
            }
        });
    }

    fn image_mesh_tagged_rgb(working: &str) {
        use crate::tests::{TAGGED_INK, assert_tagged_ink, prophoto_png, tagged_working_display};
        use vectorcraft_color::cms;

        let [r, g, b] = TAGGED_INK;
        let png = prophoto_png(4, 4, |_, _| [r, g, b, 128]);
        let settings = cms::ColorSettings { rgb: working.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 100, "height": 100}));
            run(&mut s, "edit.assignProfile", json!({"rgb": working}));
            run(&mut s, "file.place", json!({"name": "tagged.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false}));
            let before = s.doc().unwrap();
            let id = before.selection.objects[0];
            let n = before.doc.node(id).unwrap();
            let NodeKind::Image(im) = &n.kind else { panic!("a placed image") };
            let expected = tagged_working_display(&before.doc.images[&im.key]);
            let bounds = n.geometric_bounds().unwrap();
            let undo = before.history.undo.len();
            run(&mut s, "object.mesh.create", json!({"rows": 1, "cols": 1}));
            let after = s.doc().unwrap();
            assert_eq!(after.history.undo.len(), undo + 1);
            let n = after.doc.node(id).unwrap();
            assert_eq!(n.geometric_bounds().unwrap(), bounds);
            let NodeKind::Mesh(mesh) = &n.kind else { panic!("an image mesh") };
            assert_eq!(mesh.points.len(), 4);
            for point in &mesh.points {
                assert!((point.opacity - 128.0 / 255.0).abs() < 1e-6);
                assert_tagged_ink(point.color, expected);
            }
        });
    }

    #[test]
    fn both_expand_commands_leave_valid_and_damaged_meshes_unchanged_on_error() {
        for command in ["object.expand", "object.mesh.expand"] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            let (good, damaged) = (mesh(&mut s, 10.0), mesh(&mut s, 100.0));
            run(&mut s, "select.set", json!({"ids": [good.0, damaged.0]}));
            s.edit("Damage the second mesh", |d, _| {
                let node = d.node_mut(damaged).ok_or(EngineError::NoNode(damaged))?;
                if let NodeKind::Mesh(m) = &mut node.kind {
                    m.points.pop();
                }
                Ok(())
            })
            .unwrap();

            let before = s.doc().unwrap().doc.clone();
            let selection = s.doc().unwrap().selection.objects.clone();
            let undo = s.doc().unwrap().history.undo.len();
            let error = s.execute(command, &json!({})).unwrap_err();
            assert!(error.to_string().contains("gradient mesh is damaged"), "{command}: {error}");
            let after = s.doc().unwrap();
            assert_eq!(after.doc.layers, before.layers, "{command} rolls back the first mesh");
            assert_eq!(after.selection.objects, selection, "{command}");
            assert_eq!(after.history.undo.len(), undo, "{command}");
        }
    }

    #[test]
    fn both_expand_commands_keep_the_mesh_groups_object_attributes() {
        let plane = vectorcraft_doc::PerspectiveAttachment::new("right", 5.0);
        let wrap = vectorcraft_doc::TextWrap { offset: 12.0, invert: false };
        for command in ["object.expand", "object.mesh.expand"] {
            let mut s = Session::new();
            run(&mut s, "file.new", json!({"width": 200, "height": 200}));
            let id = mesh(&mut s, 10.0);
            if command == "object.mesh.expand" {
                let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100});
                run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow", "params": shadow}));
            }
            s.edit("Set fixture attributes", |d, _| {
                let node = d.node_mut(id).ok_or(EngineError::NoNode(id))?;
                node.bbox_angle = 0.5;
                let mut extras = node.extras_mut();
                extras.perspective = Some(Box::new(plane.clone()));
                extras.wrap = Some(wrap);
                Ok(())
            })
            .unwrap();

            let result = run(&mut s, command, json!({}));
            let group = NodeId(result["ids"][0].as_u64().unwrap());
            let g = s.doc().unwrap().doc.node(group).unwrap();
            assert!(matches!(g.kind, NodeKind::Group { .. }), "{command}");
            assert_eq!(g.extras().perspective.as_deref(), Some(&plane), "{command}");
            assert_eq!(g.extras().wrap, Some(wrap), "{command}");
            assert_eq!(g.bbox_angle, 0.5, "{command}");
            if command == "object.mesh.expand" {
                assert_eq!(g.appearance.effects.len(), 1, "Expand Gradient Mesh keeps the shadow on the group");
            }
        }
    }
}
