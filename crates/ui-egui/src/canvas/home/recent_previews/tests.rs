use super::*;
use craft::host::ManualJobs;
use craft::host::queue::Cancel;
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
