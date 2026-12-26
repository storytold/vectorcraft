use std::sync::Arc;

use eframe::egui_wgpu::{RendererOptions, WgpuSetup, WgpuSetupCreateNew};
use egui::{Color32, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state, default_wgpu_setup};

use super::*;

const WINDOW: Rect = Rect { min: Pos2::ZERO, max: pos2(60.0, 40.0) };
/// Pixels per point of the test window.
const PPP: f32 = 2.0;

/// The pixels of a window with stripes under `triangles` inverted within `bounds` and `clip`.
/// Without `triangles`, only the stripes are drawn.
fn drawn(triangles: Option<&[[Pos2; 3]]>, bounds: Rect, clip: Rect) -> Vec<[u8; 4]> {
    let state = create_render_state(default_wgpu_setup(), RendererOptions::PREDICTABLE);
    let invert = invert_triangles(&state).expect("inversion is available for the test window");
    let mut harness = Harness::builder()
        .with_size(WINDOW.size())
        .with_pixels_per_point(PPP)
        .with_context_setup(|ctx| ctx.all_styles_mut(|style| style.visuals.panel_fill = Color32::TRANSPARENT))
        .renderer(WgpuTestRenderer::from_render_state(state))
        .build_ui(|ui| {
            let painter = ui.ctx().layer_painter(ui.layer_id());
            let stripes = [Color32::BLACK, Color32::WHITE, Color32::from_rgba_unmultiplied(200, 60, 20, 128), Color32::from_gray(128)];
            for (i, color) in stripes.into_iter().enumerate() {
                painter.rect_filled(Rect::from_min_size(pos2(15.0 * i as f32, 0.0), vec2(15.0, 40.0)), 0.0, color);
            }
            if let Some(triangles) = triangles {
                painter.with_clip_rect(clip).add(invert(bounds, triangles));
            }
        });
    harness.run();
    harness.render().unwrap().pixels().map(|p| p.0).collect()
}

/// The two triangles of `rect`, one in each direction.
fn triangles(rect: Rect) -> [[Pos2; 3]; 2] {
    [[rect.left_top(), rect.right_top(), rect.right_bottom()], [rect.left_top(), rect.left_bottom(), rect.right_bottom()]]
}

/// Every pixel under the triangles inside the callback rectangle and clip is inverted once and keeps its alpha.
#[test]
fn the_colors_under_triangles_are_inverted_inside_the_rectangle_and_clip() {
    let rect = Rect::from_min_max(pos2(5.0, 10.0), pos2(55.0, 30.0));
    let bounds = WINDOW.with_min_x(10.0);
    let clip = Rect::from_min_max(pos2(0.0, 0.0), pos2(50.0, 40.0));
    let (plain, inverted) = (drawn(None, bounds, clip), drawn(Some(&triangles(rect)), bounds, clip));
    let inverted_area = rect.intersect(bounds).intersect(clip);
    assert_eq!(plain.len(), inverted.len());
    let width = (WINDOW.width() * PPP) as usize;
    let mut changed = 0;
    let mut inverted_partial_alpha = false;
    for (i, (before, after)) in plain.iter().zip(&inverted).enumerate() {
        let center = pos2((i % width) as f32 + 0.5, (i / width) as f32 + 0.5) / PPP;
        let [r, g, b, a] = *before;
        let expected = if inverted_area.contains(center) { [255 - r, 255 - g, 255 - b, a] } else { *before };
        for (after, expected) in after.iter().zip(expected) {
            assert!(after.abs_diff(expected) <= 1, "{center:?}: {before:?} gave {after} for {expected}");
        }
        changed += usize::from(after != before);
        inverted_partial_alpha |= inverted_area.contains(center) && (1..255).contains(&a);
    }
    assert!(changed > 0);
    assert!(inverted_partial_alpha, "the inverted area includes pixels with partial alpha");
}

/// Without triangles, the window is drawn as it is without the shape.
#[test]
fn no_triangles_invert_nothing() {
    assert!(drawn(Some(&[]), WINDOW, WINDOW) == drawn(None, WINDOW, WINDOW), "a pixel changed without a triangle over it");
}

/// Graphics with the limits of WebGL2, which has no storage buffers, take the shader and the pipeline.
#[test]
fn the_pipeline_fits_the_limits_of_webgl2() {
    let instance_descriptor = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions { noop: wgpu::NoopBackendOptions::enabled(), ..Default::default() },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    let limits = wgpu::Limits::downlevel_webgl2_defaults();
    assert_eq!(limits.max_storage_buffers_per_shader_stage, 0);
    let setup = WgpuSetupCreateNew {
        instance_descriptor,
        device_descriptor: Arc::new(move |_| wgpu::DeviceDescriptor { required_limits: limits.clone(), ..Default::default() }),
        ..WgpuSetupCreateNew::without_display_handle()
    };
    let mut state = create_render_state(WgpuSetup::CreateNew(setup), RendererOptions::default());
    let scope = state.device.push_error_scope(wgpu::ErrorFilter::Validation);
    assert!(invert_triangles(&state).is_some());
    let mut error = std::pin::pin!(scope.pop());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(matches!(error.as_mut().poll(&mut context), std::task::Poll::Ready(None)), "the pipeline is valid");

    state.target_format = wgpu::TextureFormat::Rgba8UnormSrgb;
    assert!(invert_triangles(&state).is_none(), "inversion is unavailable for an sRGB window");
}
