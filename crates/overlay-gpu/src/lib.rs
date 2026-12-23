//! Inverts the colors under selected text on the canvas ([`invert_triangles`]) on non-sRGB targets with wgpu.
//!
//! The blend state does the inversion while the window is drawn: white triangles are blended as `1 - destination`. No
//! frame is read back or copied and no texture is made. The shaders read one vertex buffer and nothing else, so the
//! pipeline is the same on WebGL2.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

use std::sync::{Mutex, PoisonError};

use eframe::egui_wgpu::{Callback, CallbackResources, CallbackTrait, RenderState, ScreenDescriptor};
use eframe::wgpu::{self, util::DeviceExt as _};
use egui::epaint::PaintCallbackInfo;
use egui::{Pos2, Rect, Shape};

/// Bytes of a vertex: two `f32` coordinates.
const VERTEX_BYTES: u64 = 8;

/// Makes the inverting pipeline for the windows `state` draws, and returns the function for
/// `vectorcraft_ui_egui::Services::invert_triangles`: the shape that inverts the colors under some triangles, which do
/// not overlap, inside a rectangle, both in window points. Graphics started again need a new function.
/// Returns `None` for sRGB targets, where the blend would complement linear values and give the wrong displayed colors.
pub fn invert_triangles(state: &RenderState) -> Option<impl Fn(Rect, &[[Pos2; 3]]) -> Shape + Send + Sync + 'static + use<>> {
    if state.target_format.is_srgb() {
        return None;
    }
    let pipeline = InvertPipeline(pipeline(&state.device, state.target_format));
    state.renderer.write().callback_resources.insert(pipeline);
    Some(|rect: Rect, triangles: &[[Pos2; 3]]| -> Shape {
        // wgpu panics on a slice of an empty vertex buffer.
        if triangles.is_empty() {
            return Shape::Noop;
        }
        let points = triangles.iter().flatten().copied().collect();
        Callback::new_paint_callback(rect, Invert { points, uploaded: Mutex::new(None) }).into()
    })
}

/// The pipeline every [`Invert`] draws with, kept by the renderer.
struct InvertPipeline(wgpu::RenderPipeline);

/// `1 - destination` for the color, and the destination's own alpha.
const INVERT: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::OneMinusDst,
        dst_factor: wgpu::BlendFactor::Zero,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
};

/// The pipeline for a window of `format`. Like the window's own pipeline, it has no depth buffer and one sample.
fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::include_wgsl!("invert.wgsl"));
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("invert_pipeline_layout"),
        bind_group_layouts: &[],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("invert_pipeline"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: VERTEX_BYTES,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2],
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState { format, blend: Some(INVERT), write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// One frame's triangles: three `points` each, in window points.
struct Invert {
    points: Vec<Pos2>,
    /// The vertices of the frame being drawn.
    uploaded: Mutex<Option<wgpu::Buffer>>,
}

impl CallbackTrait for Invert {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        _: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let contents = vertices(&self.points, screen.size_in_pixels, screen.pixels_per_point);
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("invert_vertices"),
            contents: &contents,
            usage: wgpu::BufferUsages::VERTEX,
        });
        *self.uploaded.lock().unwrap_or_else(PoisonError::into_inner) = Some(buffer);
        Vec::new()
    }

    fn paint(&self, info: PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        let uploaded = self.uploaded.lock().unwrap_or_else(PoisonError::into_inner);
        let (Some(InvertPipeline(pipeline)), Some(buffer)) = (resources.get(), uploaded.as_ref()) else { return };
        let Ok(count) = u32::try_from(buffer.size() / VERTEX_BYTES) else { return };
        // Both pixel rectangles are clamped to the window. The renderer sets a fresh scissor for each primitive.
        let viewport = info.viewport_in_pixels();
        let clip = info.clip_rect_in_pixels();
        let left = viewport.left_px.max(clip.left_px);
        let top = viewport.top_px.max(clip.top_px);
        let right = (viewport.left_px + viewport.width_px).min(clip.left_px + clip.width_px);
        let bottom = (viewport.top_px + viewport.height_px).min(clip.top_px + clip.height_px);
        if right <= left || bottom <= top {
            return;
        }
        pass.set_scissor_rect(left as u32, top as u32, (right - left) as u32, (bottom - top) as u32);
        // `vertices` places the points in the whole window.
        let [width, height] = info.screen_size_px;
        pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..count, 0..1);
    }
}

/// The vertex buffer's bytes for `points` in a window of `size` pixels: from -1 at its left and bottom edges to 1 at its
/// right and top edges.
fn vertices(points: &[Pos2], size: [u32; 2], pixels_per_point: f32) -> Vec<u8> {
    let window = Rect::from_min_size(Pos2::ZERO, egui::vec2(size[0].max(1) as f32, size[1].max(1) as f32) / pixels_per_point);
    points.iter().flat_map(|p| [2.0 * p.x / window.width() - 1.0, 1.0 - 2.0 * p.y / window.height()]).flat_map(f32::to_ne_bytes).collect()
}

#[cfg(test)]
mod tests;
