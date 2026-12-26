use super::*;
use craft::host::ManualJobs;
use craft::host::queue::Cancel;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use vectorcraft_testkit::TempDir;

fn write_document(path: &Path, preview: Option<([u8; 4], u32)>) {
    use image::ImageEncoder as _;

    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let preview = preview.map(|(pixel, width)| {
        doc.title = "Test picture ".repeat(width as usize);
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png).write_image(&pixel.repeat(width as usize), width, 1, image::ExtendedColorType::Rgba8).unwrap();
        png
    });
    let options = vectorcraft_format::SaveOptions { preview, ..Default::default() };
    std::fs::write(path, vectorcraft_format::save_with(&doc, &options).unwrap()).unwrap();
}

#[test]
fn a_recent_native_file_uses_its_embedded_preview_and_keeps_the_icon_without_one() {
    let dir = TempDir::new("home-recent-preview");
    let with = dir.join("with.vectorcraft");
    let without = dir.join("without.vectorcraft");
    let invalid = dir.join("invalid.vectorcraft");
    let other = dir.join("other.svg");
    write_document(&with, Some(([230, 30, 20, 255], 2)));
    write_document(&without, None);
    std::fs::write(&invalid, b"invalid native file").unwrap();
    std::fs::copy(&with, &other).unwrap();
    let paths = [with, without, invalid, other];
    let recent = paths.iter().map(|p| RecentFile::new(p.clone(), "Example")).collect::<Vec<_>>();
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    let request = ThumbRequest::for_cell(32.0, 1.0);
    let [with, without, invalid, other] = paths.map(ThumbKey::Recent);
    for key in [&with, &without, &invalid, &other] {
        source.revision_with(key, now, FileStamp::at);
    }
    jobs.run_all();
    source.collect(&recent, now);

    let ThumbRender::Later(job) = source.render(&with, &request) else { panic!("native preview reads use the worker") };
    let LoadedPicture::Image(image) = job(&Cancel::new()).unwrap() else { panic!("the saved preview draws") };
    assert_eq!(image.pixels[0], egui::Color32::from_rgb(230, 30, 20));

    for key in [without, invalid] {
        let ThumbRender::Later(job) = source.render(&key, &request) else { panic!("native preview reads use the worker") };
        assert!(matches!(job(&Cancel::new()).unwrap(), LoadedPicture::Blank), "a file with no readable preview keeps its icon");
    }
    assert!(matches!(source.render(&other, &request), ThumbRender::Blank), "other formats retain the file icon");
}

#[test]
fn home_paints_recent_preview_pixels_and_keeps_the_file_icon_without_a_preview() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    let dir = TempDir::new("home-panel-recent-preview");
    let preview_name = "with-preview.vectorcraft";
    let plain_name = "without-preview.vectorcraft";
    let preview = dir.join(preview_name);
    let plain = dir.join(plain_name);
    // Home's recent-file rows include the folder in their accessible names.
    let folder = plain.parent().unwrap().display();
    let preview_row_name = format!("{preview_name}, {folder}");
    let plain_row_name = format!("{plain_name}, {folder}");
    let pixel = [230, 30, 20, 255];
    write_document(&preview, Some((pixel, 2)));
    write_document(&plain, None);

    let app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    let mut panel = Panel::recording(app, |app, ui| {
        if !app.ui.recent_files.is_empty() {
            let rect = ui.available_rect_before_wrap();
            super::super::home(app, ui, rect);
        }
    });
    panel.room(egui::vec2(1000.0, 1600.0));
    let jobs = Arc::new(ManualJobs::new());
    {
        let mut app = panel.app();
        app.home_previews = Some(RecentPreviews::with_jobs(panel.ctx(), jobs.clone()));
        app.ui.recent_files = [preview, plain].map(|path| path.to_str().unwrap().to_owned()).into();
    }

    panel.frame();
    let plain_row = panel.rect_role(&plain_row_name, Role::LIST_ITEM);
    let mut before = panel.take_paint();
    // No renderer applies texture updates in this test.
    before.textures_delta.clear();
    let icon = row_images(&before, plain_row).next().expect("Home paints the file icon before the stamp probe");

    jobs.run_all(); // File stamps are collected on the next Home frame.
    panel.frame();
    jobs.run_all(); // The thumbnail jobs can now read the saved previews.
    panel.frame();

    let preview_row = panel.rect_role(&preview_row_name, Role::LIST_ITEM);
    let plain_row = panel.rect_role(&plain_row_name, Role::LIST_ITEM);
    let mut after = panel.take_paint();
    let color = egui::Color32::from_rgb(pixel[0], pixel[1], pixel[2]);
    let paints_preview = row_images(&after, preview_row).any(|mesh| {
        after.textures_delta.set.get(&mesh.texture_id).into_iter().flatten().any(|delta| {
            let egui::ImageData::Color(image) = &delta.image;
            !image.pixels.is_empty() && image.pixels.iter().all(|texel| *texel == color)
        })
    });
    after.textures_delta.clear();
    assert!(paints_preview, "the recent-file row paints the embedded document color");
    assert!(
        row_images(&after, plain_row)
            .any(|mesh| { mesh.texture_id == icon.texture_id && mesh.vertices.iter().map(|v| v.uv).eq(icon.vertices.iter().map(|v| v.uv)) }),
        "the document without an embedded preview still paints the same file icon"
    );
}

fn row_images(paint: &egui::FullOutput, row: egui::Rect) -> impl Iterator<Item = Arc<egui::Mesh>> {
    crate::tests_labels::flat_painted_shapes(&paint.shapes).into_iter().filter_map(move |shape| match shape {
        egui::Shape::Mesh(mesh)
            if mesh.texture_id != egui::TextureId::default() && !mesh.vertices.is_empty() && mesh.vertices.iter().all(|v| row.contains(v.pos)) =>
        {
            Some(mesh)
        }
        _ => None,
    })
}

#[test]
fn recent_preview_workers_keep_the_captured_read_scope() {
    let dir = TempDir::new("home-recent-preview-scope");
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let path = dir.join("outside.vectorcraft");
    write_document(&path, Some(([230, 30, 20, 255], 2)));
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[allowed.as_path()], &[]).unwrap().unwrap();
    let key = ThumbKey::Recent(path.clone());
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    let probes = Arc::new(AtomicUsize::new(0));
    vectorcraft_engine::file_access::confine(Some(&roots), || {
        source.revision_with(&key, now, {
            let probes = probes.clone();
            move |path| {
                probes.fetch_add(1, Ordering::Relaxed);
                FileStamp::at(path)
            }
        });
    });
    jobs.run_all();
    assert_eq!(probes.load(Ordering::Relaxed), 0, "a denied stamp read never reaches the probe");

    source.entries.borrow_mut().insert(path.clone(), Entry { stamp: FileStamp::at(&path), next_check: None });
    let request = ThumbRequest::for_cell(32.0, 1.0);
    let render = vectorcraft_engine::file_access::confine(Some(&roots), || source.render(&key, &request));
    let ThumbRender::Later(job) = render else { panic!("the preview is deferred") };
    assert!(matches!(job(&Cancel::new()).unwrap(), LoadedPicture::Blank), "a denied preview read keeps the file icon");
}

#[test]
fn replacing_a_recent_file_retires_its_thumbnail_and_ignores_an_older_job() {
    let dir = TempDir::new("home-recent-replace");
    let path = dir.join("art.vectorcraft");
    let replaced = dir.join("old.vectorcraft");
    write_document(&path, Some(([220, 30, 20, 255], 2)));
    let key = ThumbKey::Recent(path.clone());
    let ctx = egui::Context::default();
    let recent = [RecentFile::new(path.clone(), "Art")];
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    finish_probe(&mut source, &recent, &key, &jobs, now);
    let request = ThumbRequest::for_cell(32.0, 1.0);
    let before = source.revision(&key, &request);
    let ThumbRender::Later(old_job) = source.render(&key, &request) else { panic!("the original preview queues a job") };
    let red = egui::ColorImage::filled([2, 1], egui::Color32::RED);
    source.thumbnails.cache().put(&ctx, key.clone(), before, red);
    assert!(source.thumbnails.cache().state(&ctx, &key, before).shown().is_some());

    std::fs::rename(&path, &replaced).unwrap();
    write_document(&path, Some(([0, 100, 225, 255], 3)));
    finish_probe(&mut source, &recent, &key, &jobs, now + REFRESH);
    let after = source.revision(&key, &request);
    assert_ne!(after, before);
    assert!(source.thumbnails.cache().state(&ctx, &key, after).shown().is_none(), "the old pixels do not stand in for the replacement");
    assert!(matches!(old_job(&Cancel::new()).unwrap(), LoadedPicture::Blank));
    let ThumbRender::Later(job) = source.render(&key, &request) else { panic!("the replacement queues its own job") };
    let LoadedPicture::Image(image) = job(&Cancel::new()).unwrap() else { panic!("the replacement has a preview") };
    assert_eq!(image.pixels[0], egui::Color32::from_rgb(0, 100, 225));
}

fn finish_probe(source: &mut RecentPreviews, recent: &[RecentFile], key: &ThumbKey, jobs: &ManualJobs, now: Instant) {
    source.revision_with(key, now, FileStamp::at);
    jobs.run_all();
    source.collect(recent, now);
}

#[test]
fn home_keeps_cached_previews_while_recent_file_metadata_is_delayed() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = TempDir::new("home-recent-metadata");
    let path = dir.join("art.vectorcraft");
    let key = ThumbKey::Recent(path.clone());
    let recent = [RecentFile::new(path.clone(), "Art")];
    write_document(&path, Some(([220, 30, 20, 255], 2)));
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let request = ThumbRequest::for_cell(32.0, 1.0);
    let now = Instant::now();
    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = calls.clone();
    let probe = move |path: &Path| {
        probe_calls.fetch_add(1, Ordering::Relaxed);
        FileStamp::at(path)
    };

    // Leave the worker stopped while Home asks for a preview more than once.
    let before = source.revision_with(&key, now, probe.clone());
    assert!(matches!(source.render(&key, &request), ThumbRender::Blank));
    assert_eq!(source.revision_with(&key, now + REFRESH, probe.clone()), before);
    assert_eq!(calls.load(Ordering::Relaxed), 0, "Home never calls the metadata probe");
    jobs.run_all();
    assert_eq!(calls.load(Ordering::Relaxed), 1, "pending frames ask for one probe");
    source.collect(&recent, now + REFRESH);
    let cached = source.revision(&key, &request);
    assert_ne!(cached, before);
    assert!(matches!(source.render(&key, &request), ThumbRender::Later(_)));
    source.thumbnails.cache().put(&ctx, key.clone(), cached, egui::ColorImage::filled([2, 1], egui::Color32::RED));

    std::fs::remove_file(&path).unwrap();
    let later = now + REFRESH * 2;
    assert_eq!(source.revision_with(&key, later, probe), cached);
    assert!(source.thumbnails.cache().state(&ctx, &key, cached).shown().is_some());
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    jobs.run_all();
    source.collect(&recent, later);
    let removed = source.revision(&key, &request);
    assert_ne!(removed, cached);
    assert!(source.thumbnails.cache().state(&ctx, &key, removed).shown().is_none());
    assert!(matches!(source.render(&key, &request), ThumbRender::Blank));
}

struct RefusingStarts {
    refused: &'static [usize],
    attempts: AtomicUsize,
    accepted: ManualJobs,
}

impl RefusingStarts {
    fn new(refused: &'static [usize]) -> Self {
        Self { refused, attempts: AtomicUsize::new(0), accepted: ManualJobs::new() }
    }

    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::Relaxed)
    }
}

impl Jobs for RefusingStarts {
    fn spawn(&self, name: &str, job: Box<dyn FnOnce() + Send>) {
        let attempt = self.attempts.fetch_add(1, Ordering::Relaxed) + 1;
        if !self.refused.contains(&attempt) {
            self.accepted.spawn(name, job);
        }
    }
}

fn observe_repaints(ctx: &egui::Context) -> Arc<Mutex<Vec<Duration>>> {
    let repaints = Arc::new(Mutex::new(Vec::new()));
    let observed = repaints.clone();
    ctx.set_repaint_observer(move |info| observed.lock().unwrap().push(info.delay));
    repaints
}

#[test]
fn home_retries_refused_recent_file_probe_on_its_deadline() {
    let dir = TempDir::new("home-refused-recent-probe");
    let path = dir.join("art.vectorcraft");
    let key = ThumbKey::Recent(path.clone());
    let recent = [RecentFile::new(path.clone(), "Art")];
    write_document(&path, Some(([220, 30, 20, 255], 2)));
    let ctx = egui::Context::default();
    let jobs = Arc::new(RefusingStarts::new(&[1]));
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let repaints = observe_repaints(&ctx);
    let request = ThumbRequest::for_cell(32.0, 1.0);
    let now = Instant::now();
    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = calls.clone();

    source.collect(&recent, now);
    assert!(repaints.lock().unwrap().is_empty(), "an idle Home needs no retry");
    let before = source.revision_with(&key, now, move |path| {
        probe_calls.fetch_add(1, Ordering::Relaxed);
        FileStamp::at(path)
    });
    assert_eq!(jobs.attempts(), 1);
    assert_eq!(jobs.accepted.waiting(), 0);
    assert_eq!(*repaints.lock().unwrap(), [PROBE_RETRY], "the refused start must wake Home again");
    assert!(matches!(source.render(&key, &request), ThumbRender::Blank));

    let early = now + PROBE_RETRY / 2;
    source.collect(&recent, early);
    assert_eq!(source.revision_with(&key, early, FileStamp::at), before);
    assert_eq!(jobs.attempts(), 1, "a repaint before the deadline must not retry");
    assert_eq!(repaints.lock().unwrap().last(), Some(&(PROBE_RETRY / 2)));

    let due = now + PROBE_RETRY;
    source.collect(&recent, due);
    assert_eq!(jobs.attempts(), 2);
    assert_eq!(jobs.accepted.waiting(), 1);
    let later = due + PROBE_RETRY;
    source.collect(&recent, later);
    assert_eq!(source.revision_with(&key, later, FileStamp::at), before);
    assert_eq!(jobs.attempts(), 2, "an accepted lane does not need another start");
    assert_eq!(calls.load(Ordering::Relaxed), 0, "Home never does the metadata work inline");

    assert_eq!(jobs.accepted.run_all(), 1);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    repaints.lock().unwrap().clear();
    source.collect(&recent, later);
    source.collect(&recent, later + PROBE_RETRY);
    assert!(repaints.lock().unwrap().iter().all(Duration::is_zero), "finished work must not keep a retry active");
    assert_ne!(source.revision_with(&key, later, FileStamp::at), before);
    assert!(matches!(source.render(&key, &request), ThumbRender::Later(_)));
    assert_eq!(jobs.attempts(), 2, "collecting the result needs no more starts");
}

#[test]
fn home_retries_waiting_recent_file_probe_after_cancelling_a_running_probe() {
    let dir = TempDir::new("home-cancelled-recent-probe");
    let path = dir.join("art.vectorcraft");
    let key = ThumbKey::Recent(path.clone());
    let other_path = dir.join("other.vectorcraft");
    let other_key = ThumbKey::Recent(other_path.clone());
    let recent = [RecentFile::new(path.clone(), "Art"), RecentFile::new(other_path.clone(), "Other")];
    let only_other = &recent[1..];
    write_document(&path, Some(([220, 30, 20, 255], 2)));
    write_document(&other_path, Some(([40, 60, 210, 255], 2)));
    let ctx = egui::Context::default();
    // Refuse the second path's own lane and the running lane's continuation.
    let jobs = Arc::new(RefusingStarts::new(&[2, 3]));
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let repaints = observe_repaints(&ctx);
    let request = ThumbRequest::for_cell(32.0, 1.0);
    let now = Instant::now();
    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = calls.clone();
    let (started, running) = mpsc::channel();
    let (finish, release_probe) = mpsc::channel();
    let before = source.revision_with(&key, now, move |path| {
        probe_calls.fetch_add(1, Ordering::Relaxed);
        started.send(()).unwrap();
        release_probe.recv_timeout(Duration::from_secs(5)).unwrap();
        FileStamp::at(path)
    });

    assert_eq!(calls.load(Ordering::Relaxed), 0);
    let accepted = jobs.clone();
    let worker = std::thread::spawn(move || accepted.accepted.run_all());
    running.recv_timeout(Duration::from_secs(5)).unwrap();
    let in_flight = now + PROBE_RETRY;
    repaints.lock().unwrap().clear();
    source.collect(&recent, in_flight);
    assert_eq!(source.revision_with(&key, in_flight, FileStamp::at), before);
    assert_eq!(jobs.attempts(), 1, "a running probe needs no second lane");
    assert!(repaints.lock().unwrap().is_empty(), "a running probe will wake Home when it finishes");

    let other_calls = Arc::new(AtomicUsize::new(0));
    let counter = other_calls.clone();
    let other_before = source.revision_with(&other_key, in_flight, move |path| {
        counter.fetch_add(1, Ordering::Relaxed);
        FileStamp::at(path)
    });
    assert_eq!(jobs.attempts(), 2);
    assert_eq!(jobs.accepted.waiting(), 0);
    assert_eq!(*repaints.lock().unwrap(), [PROBE_RETRY], "queued work still needs a timer during a running probe");

    // Remove the running path while the second probe waits. A cancelled result cannot wake Home.
    let cancel_at = in_flight + PROBE_RETRY;
    source.collect(only_other, cancel_at);
    assert_eq!(jobs.attempts(), 2, "the running lane still owns the work");
    assert_eq!(repaints.lock().unwrap().last(), Some(&PROBE_RETRY));
    repaints.lock().unwrap().clear();
    finish.send(()).unwrap();
    assert_eq!(worker.join().unwrap(), 1);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(jobs.attempts(), 3, "the continuation was refused");
    assert!(repaints.lock().unwrap().is_empty(), "cancelled work did not wake Home");

    let retry_at = cancel_at + PROBE_RETRY;
    source.collect(only_other, retry_at);
    assert_eq!(jobs.attempts(), 4);
    assert_eq!(jobs.accepted.waiting(), 1);
    assert_eq!(other_calls.load(Ordering::Relaxed), 0, "retrying must stay off the UI thread");
    assert_eq!(jobs.accepted.run_all(), 1);
    assert_eq!(other_calls.load(Ordering::Relaxed), 1);
    repaints.lock().unwrap().clear();
    source.collect(only_other, retry_at);
    source.collect(only_other, retry_at + PROBE_RETRY);
    assert!(repaints.lock().unwrap().iter().all(Duration::is_zero), "finished work must not keep a retry active");
    assert!(matches!(source.render(&key, &request), ThumbRender::Blank), "cancelled work must not restore the removed entry");
    assert_ne!(source.revision_with(&other_key, retry_at, FileStamp::at), other_before);
    assert!(matches!(source.render(&other_key, &request), ThumbRender::Later(_)));
    assert_eq!(jobs.attempts(), 4, "collecting the result needs no more starts");
}
