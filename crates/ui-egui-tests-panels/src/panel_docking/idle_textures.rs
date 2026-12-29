//! An app that nobody touches makes no textures, whichever of its panels and documents float in windows of their own.
//!
//! A texture that is made again on every pass costs an upload each time. Its old image stays on the graphics card until
//! a window is painted, and a window that still names it draws nothing in its place. The memory of an app left open for
//! hours then grows.
// Clippy's test exemption doesn't cover a `cfg(all(test, …))` module's helpers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use egui::epaint::{Primitive, textures::TexturesDelta};
use egui::{Context, Pos2, RawInput, Rect, TextureId, Ui, ViewportId, ViewportInfo, vec2};
use serde_json::{Value, json};
use vectorcraft_engine::Session;

use super::*;

/// The passes in which windows open and every picture they show is drawn once.
const WARM_UP: usize = 100;
/// The passes without input that are counted.
const IDLE: usize = 200;

/// The textures as eframe and its painter keep them at the egui revision the app builds with. Every window's pass adds
/// its changes to one queue. A window that is painted uploads all the images in the queue, draws, and then frees all the
/// textures the queue names. A floating window is painted inside the main window's pass, so before the main window.
/// eframe also leaves out the paint of a window that shows what it showed before; here each pass paints.
#[derive(Default)]
struct Painter {
    queue: TexturesDelta,
    held: HashSet<TextureId>,
    /// The textures that took an image, by name, with how many they took.
    uploads: BTreeMap<String, usize>,
    /// The textures a window drew that the painter did not hold.
    missing: usize,
    /// The floating windows in the order of their last passes.
    drawn: Vec<ViewportId>,
}

impl Painter {
    fn add(&mut self, ctx: &Context, delta: TexturesDelta) {
        let textures = ctx.tex_manager();
        for id in delta.set.keys() {
            let name = textures.read().meta(*id).map_or_else(|| "freed in the pass that made it".to_owned(), |meta| meta.name.clone());
            *self.uploads.entry(name).or_default() += 1;
        }
        self.queue.append(delta);
    }

    fn paint(&mut self, shown: &[egui::ClippedPrimitive]) {
        self.held.extend(self.queue.set.drain().map(|(id, _)| id));
        self.missing += shown.iter().filter(|p| matches!(&p.primitive, Primitive::Mesh(mesh) if !self.held.contains(&mesh.texture_id))).count();
        for id in self.queue.free.drain() {
            self.held.remove(&id);
        }
    }
}

impl Drop for Painter {
    /// A queue that is dropped with changes in it panics.
    fn drop(&mut self) {
        self.queue.clear();
    }
}

/// Checks texture release in the stand-in painter only. It does not exercise eframe's painter.
#[test]
fn a_texture_free_waits_for_paint() {
    let ctx = Context::default();
    let texture = ctx.load_texture("tile", egui::ColorImage::filled([2, 2], egui::Color32::RED), Default::default());
    let id = texture.id();
    let rect = Rect::from_min_size(Pos2::ZERO, vec2(2.0, 2.0));
    let uv = Rect::from_min_size(Pos2::ZERO, vec2(1.0, 1.0));
    let mut mesh = egui::Mesh::with_texture(id);
    mesh.add_rect_with_uv(rect, uv, egui::Color32::WHITE);
    let shown = [egui::ClippedPrimitive { clip_rect: rect, primitive: Primitive::Mesh(mesh) }];
    let mut painter = Painter::default();
    let delta = ctx.tex_manager().write().take_delta();
    painter.add(&ctx, delta);
    painter.paint(&shown);
    assert_eq!(painter.missing, 0);

    drop(texture);
    let delta = ctx.tex_manager().write().take_delta();
    painter.add(&ctx, delta);
    assert!(painter.held.contains(&id));
    assert!(painter.queue.free.contains(&id));

    painter.paint(&shown);
    assert_eq!(painter.missing, 0);
    assert!(painter.queue.free.is_empty());
    assert!(!painter.held.contains(&id));
    painter.paint(&shown);
    assert_eq!(painter.missing, 1);
}

/// What the painter did in [`IDLE`] passes.
#[derive(Debug, PartialEq)]
struct Work {
    uploads: BTreeMap<String, usize>,
    missing: usize,
    /// How many more textures the painter holds than before.
    more_held: isize,
    /// How many uploads and frees wait in the queue for a paint.
    waiting: usize,
}

impl Work {
    fn none() -> Self {
        Self { uploads: BTreeMap::new(), missing: 0, more_held: 0, waiting: 0 }
    }
}

struct Scene {
    app: VectorcraftApp,
    ctx: Context,
    painter: Rc<RefCell<Painter>>,
    /// The time of the pass, which the floating windows get too.
    time: Rc<RefCell<f64>>,
    windows: HashSet<ViewportId>,
    /// What every window shows on top of the app's own content.
    extra: fn(&mut Ui),
}

fn no_extra(_: &mut Ui) {}

/// The input of a window that nobody touches.
fn input(id: ViewportId, size: egui::Vec2, time: f64) -> RawInput {
    let rect = Rect::from_min_size(Pos2::ZERO, size);
    let info = ViewportInfo { native_pixels_per_point: Some(1.0), inner_rect: Some(rect), outer_rect: Some(rect), ..Default::default() };
    RawInput {
        viewport_id: id,
        viewports: std::iter::once((id, info)).collect(),
        screen_rect: Some(rect),
        time: Some(time),
        max_texture_side: Some(8192),
        ..Default::default()
    }
}

const FLOATING: egui::Vec2 = vec2(300.0, 500.0);

impl Scene {
    /// An app with a document that shows one rectangle.
    fn new(extra: fn(&mut Ui)) -> Self {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        let ctx = crate::testing::ui_context();
        ctx.set_embed_viewports(false);
        let (painter, time) = (Rc::new(RefCell::new(Painter::default())), Rc::new(RefCell::new(0.0)));
        let (shared, now) = (Rc::clone(&painter), Rc::clone(&time));
        Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let id = viewport.ids.this;
            let raw = input(id, FLOATING, *now.borrow());
            let out = ctx.run_ui(raw, |ui| {
                (viewport.viewport_ui_cb)(ui);
                extra(ui);
            });
            let mut painter = shared.borrow_mut();
            painter.drawn.push(id);
            painter.add(ctx, out.textures_delta);
            painter.paint(&ctx.tessellate(out.shapes, out.pixels_per_point));
        });
        Self { app, ctx, painter, time, windows: HashSet::new(), extra }
    }

    /// One pass of every window. A minimized main window is not painted, but eframe still runs its whole pass while a
    /// floating window shows.
    fn pass(&mut self, main_is_painted: bool) {
        *self.time.borrow_mut() += 1.0 / 60.0;
        let time = *self.time.borrow();
        self.painter.borrow_mut().drawn.clear();
        let mut raw = input(ViewportId::ROOT, vec2(1600.0, 1000.0), time);
        for id in &self.windows {
            raw.viewports.extend(input(*id, FLOATING, time).viewports);
        }
        if let Some(main) = raw.viewports.get_mut(&ViewportId::ROOT) {
            main.minimized = Some(!main_is_painted);
        }
        let extra = self.extra;
        let out = crate::testing::part_frame_uploads(&mut self.app, &self.ctx, raw, |app, ui| {
            app.tick(ui.ctx());
            app.ui(ui);
            extra(ui);
        });
        let mut painter = self.painter.borrow_mut();
        self.windows.extend(painter.drawn.iter().copied());
        painter.add(&self.ctx, out.textures_delta);
        if main_is_painted {
            painter.paint(&self.ctx.tessellate(out.shapes, out.pixels_per_point));
        }
    }

    fn passes(&mut self, count: usize) {
        for _ in 0..count {
            self.pass(true);
        }
    }

    /// Runs `steps`, each a few passes after the one before, so the windows' pass counts differ.
    fn open(&mut self, steps: &[(&str, Value)]) {
        for (id, params) in steps {
            self.app.run(id, params.clone()).unwrap_or_else(|e| panic!("{id}: {e}"));
            self.passes(10);
        }
    }

    /// What the painter does in [`IDLE`] passes without input.
    fn idle(&mut self, main_is_painted: bool) -> Work {
        let before = {
            let mut painter = self.painter.borrow_mut();
            painter.uploads.clear();
            painter.missing = 0;
            painter.held.len()
        };
        for _ in 0..IDLE {
            self.pass(main_is_painted);
        }
        let painter = self.painter.borrow();
        Work {
            uploads: painter.uploads.clone(),
            missing: painter.missing,
            more_held: painter.held.len().cast_signed() - before.cast_signed(),
            waiting: painter.queue.set.len() + painter.queue.free.len(),
        }
    }
}

fn float(panel: &str) -> (&'static str, Value) {
    ("window.panel.float", json!({"panel": panel}))
}

/// Two floating panels, and a floating document beside a floating panel, each opened in both orders. An image that is
/// kept by the pass count of one window looks old in another window with a higher count, so the order the windows open
/// in decides which images would be made again.
#[test]
fn idle_floating_windows_make_no_textures() {
    let _steady = crate::testing::steady_inputs();
    crate::testing::wait_for_cjk_fonts();
    let document = || ("window.arrange.floatInWindow", json!({}));
    let scenes = [
        ("Layers, then Properties", [float("layers"), float("properties")]),
        ("Properties, then Layers", [float("properties"), float("layers")]),
        ("a document, then Layers", [document(), float("layers")]),
        ("Layers, then a document", [float("layers"), document()]),
    ];
    for (name, steps) in scenes {
        let mut scene = Scene::new(no_extra);
        scene.passes(5);
        scene.open(&steps);
        scene.passes(WARM_UP);
        assert_eq!(scene.painter.borrow().drawn.len(), 2, "{name}: both float in windows of their own");
        assert_eq!(scene.idle(true), Work::none(), "{name}");
        // The main window is minimized and the floating windows still show.
        assert_eq!(scene.idle(false), Work::none(), "{name}, with the main window not painted");
        assert_eq!(scene.painter.borrow().drawn.len(), 2, "{name}: both still show");
    }
}

/// A picture that is made again on every pass, which the count above must find.
#[test]
fn a_texture_made_again_on_every_pass_is_counted() {
    let _steady = crate::testing::steady_inputs();
    crate::testing::wait_for_cjk_fonts();
    let mut scene = Scene::new(|ui| {
        let texture = ui.ctx().load_texture("remade", egui::ColorImage::filled([2, 2], egui::Color32::RED), Default::default());
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(2.0, 2.0));
        ui.painter().image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
    });
    scene.open(&[float("layers"), float("properties")]);
    scene.passes(WARM_UP);
    let work = scene.idle(true);
    // The main window and the two floating ones each make one on a pass.
    assert_eq!(work.uploads.values().sum::<usize>(), 3 * IDLE, "{work:?}");
}
