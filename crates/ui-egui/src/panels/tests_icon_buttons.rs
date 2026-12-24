//! Headless frames of the Align and Pathfinder panels' icon buttons: each icon fills its glyph square as the app's
//! Lucide icons do.

use egui::epaint::ImageDelta;
use egui::{ImageData, Rect, Shape, TextureId};
use serde_json::json;

use super::tests_appearance::{app_with_rect, run};
use super::*;
use crate::tests::panel_harness::Panel;

/// The share of its square a Lucide icon's art may span: the Lucide grid keeps 2 of its 24 units clear on each side.
const LUCIDE_ART: f32 = 20.0 / 24.0;

/// The pixels per point of the frames whose icons are measured.
const SCALE: f32 = 2.0;

/// The longer side of the inked pixels of the icon drawn inside `rect`, as a share of the icon's side. Icons share a
/// texture, so the icon's pixels are the part of it that its mesh shows.
fn ink_share(shapes: &[Shape], uploads: &[(TextureId, ImageDelta)], rect: Rect) -> f32 {
    let mut shares = shapes.iter().filter_map(|shape| match shape {
        Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() && rect.contains_rect(mesh.calc_bounds()) => {
            let uv = Rect::from_points(&mesh.vertices.iter().map(|v| v.uv).collect::<Vec<_>>());
            let side = mesh.calc_bounds().width() * SCALE;
            let [left, top] = [uv.min.x / uv.width(), uv.min.y / uv.height()].map(|at| (at * side).round() as usize);
            let side = side.round() as usize;
            // The latest upload that holds the icon: a new texture is uploaded blank first.
            let pixel = uploads.iter().rev().filter(|(id, _)| *id == mesh.texture_id).find_map(|(_, upload)| {
                let ImageData::Color(image) = &upload.image;
                let (x, y) = upload.pos.map_or((Some(left), Some(top)), |[x, y]| (left.checked_sub(x), top.checked_sub(y)));
                let (x, y) = (x?, y?);
                let [w, h] = image.size;
                (x + side <= w && y + side <= h).then_some(move |dx: usize, dy: usize| image.pixels[(y + dy) * w + x + dx])
            });
            let Some(pixel) = pixel else { panic!("the frame uploads no pixels for the icon in {rect:?}") };
            let inked = |x: usize, y: usize| pixel(x, y).a() > 0;
            let cols: Vec<usize> = (0..side).filter(|&x| (0..side).any(|y| inked(x, y))).collect();
            let rows: Vec<usize> = (0..side).filter(|&y| (0..side).any(|x| inked(x, y))).collect();
            let span = |v: &[usize]| v.first().zip(v.last()).map_or(0, |(a, b)| b - a + 1);
            Some(span(&cols).max(span(&rows)) as f32 / side as f32)
        }
        _ => None,
    });
    shares.next().unwrap_or_else(|| panic!("no icon drawn in {rect:?}"))
}

/// Two selected rectangles, so every button is on.
fn two_rects() -> VectorcraftApp {
    let mut app = app_with_rect();
    run(&mut app, "shape.rectangle", json!({"x": 50, "y": 50, "width": 100, "height": 100}));
    run(&mut app, "select.all", json!({}));
    app
}

fn assert_full_size(draw: fn(&mut VectorcraftApp, &mut egui::Ui), names: &[&str]) {
    let mut panel = Panel::new(two_rects(), draw);
    // A new pixel density draws every icon again, so the frame uploads their pixels.
    let (shapes, uploads) = panel.paint_at(SCALE);
    for name in names {
        let share = ink_share(&shapes, &uploads, panel.rect(name));
        assert!(share >= LUCIDE_ART, "{name}: the icon spans {share} of its square, less than a Lucide icon's {LUCIDE_ART}");
    }
}

#[test]
fn the_align_panel_icons_fill_their_square() {
    let mut names: Vec<&str> = align::ALIGN.iter().chain(&align::DISTRIBUTE).map(|r| r.1).collect();
    names.extend(["Vertical Distribute Space", "Horizontal Distribute Space"]);
    assert_full_size(align::show, &names);
}

#[test]
fn the_outside_edge_align_icons_fill_their_square() {
    let names: Vec<&str> = align::ALIGN_OUTSIDE.iter().map(|r| r.1).collect();
    assert_full_size(
        |app, ui| {
            app.session.prefs.align_outside_edges = true;
            align::show(app, ui);
        },
        &names,
    );
}

#[test]
fn the_push_together_icons_fill_their_square() {
    assert_full_size(
        |app, ui| {
            app.session.prefs.align_push_together = true;
            align::show(app, ui);
        },
        &["Vertical Push Together", "Horizontal Push Together"],
    );
}

/// The colors the icon meshes inside `rect` are tinted with, sorted and without repeats.
fn icon_tints(shapes: &[Shape], rect: Rect) -> Vec<[u8; 4]> {
    let mut tints: Vec<[u8; 4]> = shapes
        .iter()
        .filter_map(|shape| match shape {
            Shape::Mesh(mesh) if mesh.texture_id != TextureId::default() && rect.contains_rect(mesh.calc_bounds()) => Some(mesh),
            _ => None,
        })
        .flat_map(|mesh| mesh.vertices.iter().map(|v| v.color.to_array()))
        .collect();
    tints.sort_unstable();
    tints.dedup();
    tints
}

#[test]
fn the_shape_modes_dim_with_the_pathfinders_while_they_are_off() {
    let mut app = app_with_rect();
    run(&mut app, "select.none", json!({}));
    let mut panel = Panel::new(app, pathfinder::show);
    let (shapes, _) = panel.paint_at(2.0);
    let off = icon_tints(&shapes, panel.rect("Divide"));
    assert!(!off.is_empty(), "no icon drawn for Divide");
    for (_, name, _) in pathfinder::SHAPE_MODES {
        assert_eq!(icon_tints(&shapes, panel.rect(name)), off, "{name} is off and should be painted as the off Divide button is");
    }
}

#[test]
fn the_pathfinder_panel_icons_fill_their_square() {
    let names: Vec<&str> = pathfinder::SHAPE_MODES.iter().chain(&pathfinder::PATHFINDERS).map(|r| r.1).collect();
    assert_full_size(pathfinder::show, &names);
}
