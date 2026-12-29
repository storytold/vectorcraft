use super::*;
use craft::host::ManualJobs;
use craft::ui::shell::RecentView;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use vectorcraft_testkit::TempDir;

/// A document at `path` that embeds a preview one pixel high: a color and how many pixels of it.
fn write_document(path: &Path, preview: Option<([u8; 4], u32)>) {
    write_pixels(path, preview.map(|(pixel, width)| pixel.repeat(width as usize)));
}

fn write_pixels(path: &Path, preview: Option<Vec<u8>>) {
    use image::ImageEncoder as _;

    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let preview = preview.map(|rgba| {
        let width = rgba.len() / 4;
        doc.title = "Test picture ".repeat(width);
        let mut png = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut png);
        encoder.write_image(&rgba, u32::try_from(width).unwrap(), 1, image::ExtendedColorType::Rgba8).unwrap();
        png
    });
    let options = vectorcraft_format::SaveOptions { preview, ..Default::default() };
    std::fs::write(path, vectorcraft_format::save_with(&doc, &options).unwrap()).unwrap();
}

/// The preview side the tests ask for, unless they compare two sizes.
const SIDE: u32 = 32;
const RED: [u8; 4] = [230, 30, 20, 255];

/// The picture Home draws for `key` now, or `None` for the file icon.
fn shown(source: &RecentPreviews, key: &ThumbKey) -> Option<egui::ColorImage> {
    match source.render(key, &ThumbRequest::for_cell(32.0, 1.0)) {
        ThumbRender::Ready(image) => Some(image),
        ThumbRender::Blank => None,
        _ => panic!("Home paints an empty cell for a picture that is still to come"),
    }
}

fn shown_color(source: &RecentPreviews, key: &ThumbKey) -> Option<egui::Color32> {
    shown(source, key).map(|image| image.pixels[0])
}

fn finish_probe(source: &mut RecentPreviews, recent: &[RecentFile], key: &ThumbKey, jobs: &ManualJobs, now: Instant) {
    source.revision_with(key, SIDE, now, FileStamp::at);
    jobs.run_all();
    source.collect(recent, now);
}

#[test]
fn measuring_home_leaves_preview_probes_for_the_real_pass() {
    let dir = TempDir::new("home-recent-measure");
    let path = dir.join("art.vectorcraft");
    write_document(&path, Some((RED, 2)));
    let recent = [RecentFile::new(path.clone(), "Art")];
    let key = ThumbKey::Recent(path);
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let request = ThumbRequest::for_cell(32.0, 1.0);

    craft::ui::runtime::measure::run(&ctx, || {
        source.refresh(&recent);
        source.revision(&key, &request);
    });
    assert_eq!(jobs.waiting(), 0, "measuring does not start a probe");

    source.refresh(&recent);
    source.revision(&key, &request);
    assert_eq!(jobs.run_all(), 1, "the real pass starts the probe");

    craft::ui::runtime::measure::run(&ctx, || {
        source.refresh(&recent);
        assert!(shown(&source, &key).is_none(), "measuring leaves the finished probe in the queue");
    });
    source.refresh(&recent);
    assert!(shown(&source, &key).is_some(), "the real pass takes the finished probe");
}

#[test]
fn pausing_home_drops_queued_probes_and_keeps_ready_previews() {
    let dir = TempDir::new("home-paused-recent-probes");
    let ready = dir.join("ready.vectorcraft");
    let waiting = dir.join("waiting.vectorcraft");
    write_document(&ready, Some((RED, 2)));
    write_document(&waiting, Some((RED, 2)));
    let recent = [RecentFile::new(ready.clone(), "Ready"), RecentFile::new(waiting.clone(), "Waiting")];
    let ready = ThumbKey::Recent(ready);
    let waiting = ThumbKey::Recent(waiting);
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());

    finish_probe(&mut source, &recent, &ready, &jobs, Instant::now());
    let picture = shown(&source, &ready).unwrap();
    source.revision_with(&waiting, SIDE, Instant::now(), FileStamp::at);
    assert_eq!(source.probes.counts().queued, 1);

    source.pause();
    assert_eq!(source.probes.counts().queued, 0);
    jobs.run_all();
    assert_eq!(shown(&source, &ready), Some(picture.clone()));
    assert!(shown(&source, &waiting).is_none());

    finish_probe(&mut source, &recent, &waiting, &jobs, Instant::now());
    assert_eq!(shown(&source, &waiting), Some(picture));
}

#[test]
fn a_recent_native_file_uses_its_embedded_preview_and_keeps_the_icon_without_one() {
    let dir = TempDir::new("home-recent-preview");
    let [with, template, without, invalid, clear, other] =
        ["with.vectorcraft", "template.VCTemplate", "without.vectorcraft", "invalid.vectorcraft", "clear.vectorcraft", "other.svg"]
            .map(|name| dir.join(name));
    write_document(&with, Some((RED, 2)));
    std::fs::copy(&with, &template).unwrap();
    write_document(&without, None);
    std::fs::write(&invalid, b"invalid native file").unwrap();
    write_document(&clear, Some(([230, 30, 20, 0], 2)));
    std::fs::copy(&with, &other).unwrap();
    let paths = [with, template, without, invalid, clear, other];
    let recent = paths.iter().map(|p| RecentFile::new(p.clone(), "Example")).collect::<Vec<_>>();
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    let keys = paths.map(ThumbKey::Recent);
    for key in &keys {
        source.revision_with(key, SIDE, now, FileStamp::at);
    }
    let colors = |source: &RecentPreviews| keys.each_ref().map(|key| shown_color(source, key));
    assert_eq!(colors(&source), [None; 6], "every file keeps its icon until its preview is read");
    jobs.run_all();
    source.collect(&recent, now);

    let red = Some(egui::Color32::from_rgb(RED[0], RED[1], RED[2]));
    // A file with no preview, an unreadable or a fully transparent one, and another format keep the icon.
    assert_eq!(colors(&source), [red, red, None, None, None, None]);
}

/// Home's list keeps both files' icons until the previews are read, then paints the embedded one. Its Grid button
/// shows the same files as cards, and the preview stays painted while it is read again at the card's size.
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
    write_document(&preview, Some((RED, 2)));
    write_document(&plain, None);

    let app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    assert_eq!(app.ui.home_view, RecentView::List, "Home starts with the list");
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
    let icon = row_images(&before, plain_row).next().expect("Home paints the file icon before the previews are read");
    let has_icon = |paint: &egui::FullOutput, row, icon: &egui::Mesh| {
        row_images(paint, row)
            .any(|mesh| mesh.texture_id == icon.texture_id && mesh.vertices.iter().map(|v| v.uv).eq(icon.vertices.iter().map(|v| v.uv)))
    };
    let preview_row = panel.rect_role(&preview_row_name, Role::LIST_ITEM);
    assert!(has_icon(&before, preview_row, &icon), "the file with a preview shows its icon until the preview is read");

    // An icon keeps to whole pixels inside its place, so the one of a card can be a pixel smaller than a row's.
    panel.click_role("Grid", Role::RADIO_BUTTON);
    let plain_card = panel.rect_role(plain_name, Role::LIST_ITEM);
    let mut before = panel.take_paint();
    before.textures_delta.clear();
    let card_icon = row_images(&before, plain_card).next().expect("a card paints the file icon before the previews are read");
    panel.click_role("List", Role::RADIO_BUTTON);
    assert_eq!(panel.app().ui.home_view, RecentView::List);

    assert!(jobs.waiting() > 0, "the previews are read on the worker");
    jobs.run_all();
    panel.frame();
    let preview_row = panel.rect_role(&preview_row_name, Role::LIST_ITEM);
    let plain_row = panel.rect_role(&plain_row_name, Role::LIST_ITEM);
    let mut after = panel.take_paint();
    let paints_preview = paints_red(&after, preview_row);
    after.textures_delta.clear();
    assert!(paints_preview, "the recent-file row paints the embedded document color");
    assert!(has_icon(&after, plain_row, &icon), "the document without an embedded preview still paints the same file icon");

    panel.click_role("Grid", Role::RADIO_BUTTON);
    assert_eq!(panel.app().ui.home_view, RecentView::Grid);
    for read_again in [false, true] {
        if read_again {
            assert!(jobs.waiting() > 0, "the preview is read again at the card's size");
            jobs.run_all();
            panel.frame();
        }
        let preview_card = panel.rect_role(preview_name, Role::LIST_ITEM);
        let plain_card = panel.rect_role(plain_name, Role::LIST_ITEM);
        assert!(preview_card.height() > preview_row.height(), "a card is taller than a row");
        let mut grid = panel.take_paint();
        let (preview_painted, plain_painted) = (paints_red(&grid, preview_card), paints_red(&grid, plain_card));
        grid.textures_delta.clear();
        assert!(preview_painted && !plain_painted, "only the card with an embedded preview paints it, read again: {read_again}");
        assert!(has_icon(&grid, plain_card, &card_icon), "the card without a preview paints the file icon");
    }
}

/// Whether a picture that is `RED` throughout, uploaded in `paint`, is drawn in `row`.
fn paints_red(paint: &egui::FullOutput, row: egui::Rect) -> bool {
    let color = egui::Color32::from_rgb(RED[0], RED[1], RED[2]);
    row_images(paint, row).any(|mesh| {
        paint.textures_delta.set.get(&mesh.texture_id).into_iter().flatten().any(|delta| {
            let egui::ImageData::Color(image) = &delta.image;
            !image.pixels.is_empty() && image.pixels.iter().all(|texel| *texel == color)
        })
    })
}

/// The view the user picked for Home's recent files is saved, and preferences from before it was saved show the list.
#[test]
fn the_home_view_is_saved_and_older_preferences_show_the_list() {
    let grid = crate::UiState { home_view: RecentView::Grid, draw_mode: 1, ..Default::default() };
    let mut saved = serde_json::to_value(&grid).unwrap();
    let back: crate::UiState = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(back.home_view, RecentView::Grid);
    assert!(saved.as_object_mut().unwrap().remove("home_view").is_some());
    let older: crate::UiState = serde_json::from_value(saved.clone()).unwrap();
    assert_eq!(older.home_view, RecentView::List);
    for value in [serde_json::json!("unknown"), serde_json::json!(42)] {
        saved["home_view"] = value;
        let back: crate::UiState = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(back.home_view, RecentView::List);
        assert_eq!(back.draw_mode, grid.draw_mode);
    }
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

#[cfg(any(unix, windows))]
#[test]
fn opening_a_recent_preview_checks_the_open_file_against_the_read_roots() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let dir = TempDir::new("home-recent-open-checked");
    let other = dir.join("other");
    std::fs::create_dir(&other).unwrap();
    let path = dir.join("art.vectorcraft");
    write_document(&path, Some((RED, 2)));

    let outside = AutomationRoots::new(&[other.as_path()], &[]).unwrap().unwrap();
    let inside = AutomationRoots::new(&[path.parent().unwrap()], &[]).unwrap().unwrap();
    assert!(confine(Some(&outside), || open_checked(&path)).is_err());
    assert!(confine(Some(&inside), || open_checked(&path)).is_ok());
}

#[test]
fn recent_preview_workers_keep_the_captured_read_scope() {
    let dir = TempDir::new("home-recent-preview-scope");
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let path = dir.join("outside.vectorcraft");
    let recent = [RecentFile::new(path.clone(), "Outside")];
    write_document(&path, Some((RED, 2)));
    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[allowed.as_path()], &[]).unwrap().unwrap();
    let key = ThumbKey::Recent(path.clone());
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    let probes = Arc::new(AtomicUsize::new(0));
    vectorcraft_engine::file_access::confine(Some(&roots), || {
        source.revision_with(&key, SIDE, now, {
            let probes = probes.clone();
            move |path| {
                probes.fetch_add(1, Ordering::Relaxed);
                FileStamp::at(path)
            }
        });
    });
    jobs.run_all();
    assert_eq!(probes.load(Ordering::Relaxed), 0, "a denied stamp read never reaches the probe");
    source.collect(&recent, now);
    assert_eq!(shown(&source, &key), None, "a denied preview read keeps the file icon");

    finish_probe(&mut source, &recent, &key, &jobs, now + REFRESH);
    assert!(shown(&source, &key).is_some(), "a check outside the scope reads the preview");
}

/// Home drawn for a limited request shows the icon of a file whose preview was ready until a probe finds that the request
/// may read the file, and leaves that look at the disk to the worker. The user keeps every preview.
#[test]
fn a_ready_preview_is_not_drawn_for_a_request_that_may_not_read_the_file() {
    let dir = TempDir::new("home-recent-preview-confined");
    let allowed = dir.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let (path, inside) = (dir.join("outside.vectorcraft"), allowed.join("inside.vectorcraft"));
    let recent = [RecentFile::new(path.clone(), "Outside"), RecentFile::new(inside.clone(), "Inside")];
    let (key, kept) = (ThumbKey::Recent(path.clone()), ThumbKey::Recent(inside.clone()));
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    for (path, key) in [(&path, &key), (&inside, &kept)] {
        write_document(path, Some((RED, 2)));
        finish_probe(&mut source, &recent, key, &jobs, now);
        assert!(shown(&source, key).is_some());
        let revision = source.revision_with(key, SIDE, now, FileStamp::at);
        source.thumbnails.cache().put(&ctx, key.clone(), revision, egui::ColorImage::filled([2, 1], egui::Color32::RED));
    }

    let roots = vectorcraft_engine::file_access::AutomationRoots::new(&[allowed.as_path()], &[]).unwrap().unwrap();
    // The revision and the picture of each file as Home draws them for the limited request.
    let drawn = |source: &mut RecentPreviews, now: Instant| {
        vectorcraft_engine::file_access::confine(Some(&roots), || {
            source.collect(&recent, now);
            [&key, &kept].map(|key| (source.revision_with(key, SIDE, now, FileStamp::at), shown(source, key)))
        })
    };
    for (key, (revision, picture)) in [&key, &kept].into_iter().zip(drawn(&mut source, now)) {
        assert_eq!((revision, picture), (Revision::default(), None), "no probe has allowed the file yet");
        assert!(source.thumbnails.cache().state(&ctx, key, revision).shown().is_none(), "the picture drawn before does not stand in");
        assert!(shown(&source, key).is_some(), "the user keeps the preview");
    }
    assert_eq!(source.probes.counts().queued, 2, "the worker looks the files up");
    jobs.run_all();
    let [(outside, denied), (revision, allowed)] = drawn(&mut source, now);
    assert_eq!((outside, denied), (Revision::default(), None));
    assert_ne!(revision, Revision::default());
    assert_eq!(allowed, shown(&source, &kept));
    assert!(allowed.is_some(), "the request may read the file");
    assert_eq!(source.probes.counts().queued, 0, "a finding holds until the next regular check");

    // The user's check of a file that a request was refused does not wait for the next regular one.
    source.revision_with(&key, SIDE, now, FileStamp::at);
    assert_eq!(source.probes.counts().queued, 1);
    jobs.run_all();
    source.collect(&recent, now);
    assert!(shown(&source, &key).is_some());

    // A version that the user's check read is looked up again for the limited request.
    write_document(&inside, Some((RED, 3)));
    finish_probe(&mut source, &recent, &kept, &jobs, now + REFRESH);
    assert_eq!(drawn(&mut source, now + REFRESH)[1], (Revision::default(), None));
    jobs.run_all();
    let (_, picture) = &drawn(&mut source, now + REFRESH)[1];
    assert_eq!(picture, &shown(&source, &kept));
    assert!(picture.is_some());

    // A picture read from a file outside the folder does not pass for the file there now: that one is read.
    source.entries.borrow_mut().get_mut(&inside).unwrap().shown.real = Some(path.clone());
    drawn(&mut source, now + REFRESH * 2);
    jobs.run_all();
    assert!(drawn(&mut source, now + REFRESH * 2)[1].1.is_some());
    assert_ne!(source.entries.borrow()[&inside].shown.real.as_deref(), Some(path.as_path()));
}

/// A preview that is ready stays while it is read at the size of the other view, without waiting for the next check.
/// A check of an unchanged file at the same size keeps the picture and its revision.
#[test]
fn a_preview_is_read_again_only_for_another_size() {
    let dir = TempDir::new("home-recent-size");
    let path = dir.join("art.vectorcraft");
    write_document(&path, Some((RED, 2)));
    let key = ThumbKey::Recent(path.clone());
    let recent = [RecentFile::new(path, "Art")];
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    finish_probe(&mut source, &recent, &key, &jobs, now);
    let small = shown(&source, &key).expect("the preview is read");
    assert_eq!(small.size[0], SIDE as usize);
    let revision = source.revision_with(&key, SIDE, now, FileStamp::at);
    assert_eq!(jobs.waiting(), 0, "no check is due yet");

    finish_probe(&mut source, &recent, &key, &jobs, now + REFRESH);
    assert_eq!(source.revision_with(&key, SIDE, now + REFRESH, FileStamp::at), revision, "an unchanged file keeps its picture");

    assert_eq!(source.revision_with(&key, SIDE * 2, now + REFRESH, FileStamp::at), revision);
    assert_eq!(jobs.waiting(), 1, "another size is read at once");
    assert_eq!(shown(&source, &key), Some(small), "the ready picture stays until then");
    jobs.run_all();
    source.collect(&recent, now + REFRESH);
    assert_ne!(source.revision_with(&key, SIDE * 2, now + REFRESH, FileStamp::at), revision);
    assert_eq!(shown(&source, &key).map(|image| image.size[0]), Some(SIDE as usize * 2));
}

/// Artwork too faint to see in a small picture keeps the file icon there, and shows in a larger one.
#[test]
fn a_preview_with_nothing_visible_at_one_size_is_read_at_another() {
    const WIDE: u32 = 512;
    let dir = TempDir::new("home-recent-faint");
    let path = dir.join("art.vectorcraft");
    let mut pixels = vec![0; WIDE as usize * 4];
    pixels[..4].copy_from_slice(&[255, 255, 255, 2]);
    write_pixels(&path, Some(pixels));
    let key = ThumbKey::Recent(path.clone());
    let recent = [RecentFile::new(path, "Art")];
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    finish_probe(&mut source, &recent, &key, &jobs, now);
    assert_eq!(shown(&source, &key), None, "nothing is visible in the small picture");

    source.revision_with(&key, WIDE, now, FileStamp::at);
    jobs.run_all();
    source.collect(&recent, now);
    assert_eq!(shown(&source, &key).map(|image| (image.size, image.pixels[0].a())), Some(([WIDE as usize, 1], 2)));
}

/// A file that changes while it is read keeps the picture shown, and the next check reads the new version.
#[test]
fn a_file_changed_during_the_read_is_read_at_the_next_check() {
    let dir = TempDir::new("home-recent-changing");
    let path = dir.join("art.vectorcraft");
    write_document(&path, Some((RED, 2)));
    let key = ThumbKey::Recent(path.clone());
    let recent = [RecentFile::new(path.clone(), "Art")];
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    finish_probe(&mut source, &recent, &key, &jobs, now);
    let red = shown_color(&source, &key).expect("the preview is read");

    write_document(&path, Some(([0, 100, 225, 255], 3)));
    source.revision_with(&key, SIDE, now + REFRESH, |path| {
        let stamp = FileStamp::at(path);
        write_document(path, Some(([20, 200, 40, 255], 4)));
        stamp
    });
    jobs.run_all();
    source.collect(&recent, now + REFRESH);
    assert_eq!(shown_color(&source, &key), Some(red));

    finish_probe(&mut source, &recent, &key, &jobs, now + REFRESH * 2);
    assert_eq!(shown_color(&source, &key), Some(egui::Color32::from_rgb(20, 200, 40)));
}

/// A file that can't be opened shows its icon, and its preview once it can be, though its stamp may be the same.
#[cfg(unix)]
#[test]
fn a_file_that_could_not_be_opened_is_tried_again() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = TempDir::new("home-recent-locked");
    let path = dir.join("art.vectorcraft");
    write_document(&path, Some((RED, 2)));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&path).is_ok() {
        return; // An administrator can open the file all the same.
    }
    let stamp = FileStamp::at(&path);
    assert!(stamp.is_some(), "the file's metadata can still be read");
    let read_now = || read_version(&path, SIDE, &Mutex::default(), &Cancel::new(), |_| false, FileStamp::at);
    let Found::New(read) = read_now() else { panic!("the file icon replaces an earlier picture") };
    assert!(read.stamp.is_none() && read.preview.is_none(), "no stamp is kept, so the next check reads the file");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let Found::New(read) = read_now() else { panic!("the file can be read now") };
    assert_eq!((read.stamp, read.side()), (FileStamp::at(&path), Some(SIDE)));
}

#[test]
fn a_busy_probe_keeps_the_preview_and_retries_at_its_deadline() {
    let dir = TempDir::new("home-recent-turn");
    let path = dir.join("art.vectorcraft");
    write_document(&path, Some((RED, 2)));
    let key = ThumbKey::Recent(path.clone());
    let recent = [RecentFile::new(path.clone(), "Art")];
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    finish_probe(&mut source, &recent, &key, &jobs, now);
    let before = source.revision_with(&key, SIDE, now, FileStamp::at);
    let picture = shown(&source, &key).unwrap();

    let turn = Arc::clone(&source.turn);
    let other = turn.lock().unwrap();
    source.revision_with(&key, SIDE * 2, now, FileStamp::at);
    assert_eq!(jobs.run_all(), 1);
    source.collect(&recent, now);
    let due = now + PROBE_RETRY;
    assert!(source.entries.borrow()[&path].waiting_for_turn, "another probe has the turn");
    assert_eq!(shown(&source, &key), Some(picture));

    let repaints = observe_repaints(&ctx);
    let early = now + PROBE_RETRY / 2;
    let side = SIDE * 3;
    assert_eq!(source.revision_with(&key, side, early, FileStamp::at), before);
    assert_eq!(jobs.waiting(), 0, "a size change still waits for the retry");
    assert_eq!(repaints.lock().unwrap().last(), Some(&(PROBE_RETRY / 2)));

    drop(other);
    assert_eq!(source.revision_with(&key, side, due, FileStamp::at), before);
    assert_eq!(jobs.run_all(), 1);
    source.collect(&recent, due);
    assert_eq!(shown(&source, &key).unwrap().size[0], side as usize);
}

/// The end of one file's read makes a file that waited for it due at once.
#[test]
fn a_waiting_file_is_read_when_another_read_ends() {
    let dir = TempDir::new("home-recent-next-turn");
    let paths = [dir.join("first.vectorcraft"), dir.join("second.vectorcraft")];
    for path in &paths {
        write_document(path, Some((RED, 2)));
    }
    let recent = paths.each_ref().map(|path| RecentFile::new(path.clone(), "Art"));
    let [first, second] = paths.map(ThumbKey::Recent);
    let ctx = egui::Context::default();
    let jobs = Arc::new(ManualJobs::new());
    let mut source = RecentPreviews::with_jobs(&ctx, jobs.clone());
    let now = Instant::now();
    let turn = Arc::clone(&source.turn);
    let other = turn.lock().unwrap();
    finish_probe(&mut source, &recent, &second, &jobs, now);
    assert_eq!(shown(&source, &second), None, "the turn is taken");
    drop(other);

    finish_probe(&mut source, &recent, &first, &jobs, now);
    assert!(shown(&source, &first).is_some());
    finish_probe(&mut source, &recent, &second, &jobs, now);
    assert!(shown(&source, &second).is_some(), "the second file is read without waiting for its retry");
}

#[test]
fn a_canceled_probe_reads_no_preview() {
    let dir = TempDir::new("home-recent-canceled");
    let path = dir.join("art.vectorcraft");
    write_document(&path, Some((RED, 2)));
    let (turn, cancel) = (Mutex::new(()), Cancel::new());
    let read = read_version(
        &path,
        SIDE,
        &turn,
        &cancel,
        |_| false,
        |path| {
            cancel.cancel();
            FileStamp::at(path)
        },
    );
    assert!(matches!(read, Found::Keep));
    assert!(matches!(read_version(&path, SIDE, &turn, &Cancel::new(), |_| false, FileStamp::at), Found::New(read) if read.side() == Some(SIDE)));
}

#[test]
fn replacing_a_recent_file_retires_its_thumbnail() {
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
    let before = source.revision_with(&key, SIDE, now, FileStamp::at);
    assert_eq!(shown_color(&source, &key), Some(egui::Color32::from_rgb(220, 30, 20)));
    let red = egui::ColorImage::filled([2, 1], egui::Color32::RED);
    source.thumbnails.cache().put(&ctx, key.clone(), before, red);
    assert!(source.thumbnails.cache().state(&ctx, &key, before).shown().is_some());

    std::fs::rename(&path, &replaced).unwrap();
    write_document(&path, Some(([0, 100, 225, 255], 3)));
    finish_probe(&mut source, &recent, &key, &jobs, now + REFRESH);
    let after = source.revision_with(&key, SIDE, now + REFRESH, FileStamp::at);
    assert_ne!(after, before);
    assert!(source.thumbnails.cache().state(&ctx, &key, after).shown().is_none(), "the old pixels do not stand in for the replacement");
    assert_eq!(shown_color(&source, &key), Some(egui::Color32::from_rgb(0, 100, 225)));
}

#[test]
fn home_keeps_cached_previews_while_recent_file_metadata_is_delayed() {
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
    let before = source.revision_with(&key, SIDE, now, probe.clone());
    assert_eq!(shown(&source, &key), None);
    assert_eq!(source.revision_with(&key, SIDE, now + REFRESH, probe.clone()), before);
    assert_eq!(calls.load(Ordering::Relaxed), 0, "Home never calls the metadata probe");
    jobs.run_all();
    assert_eq!(calls.load(Ordering::Relaxed), 1, "pending frames ask for one probe");
    source.collect(&recent, now + REFRESH);
    let cached = source.revision(&key, &request);
    assert_ne!(cached, before);
    assert!(shown(&source, &key).is_some());
    source.thumbnails.cache().put(&ctx, key.clone(), cached, egui::ColorImage::filled([2, 1], egui::Color32::RED));

    std::fs::remove_file(&path).unwrap();
    let later = now + REFRESH * 2;
    assert_eq!(source.revision_with(&key, SIDE, later, probe), cached);
    assert!(source.thumbnails.cache().state(&ctx, &key, cached).shown().is_some());
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    jobs.run_all();
    source.collect(&recent, later);
    let removed = source.revision(&key, &request);
    assert_ne!(removed, cached);
    assert!(source.thumbnails.cache().state(&ctx, &key, removed).shown().is_none());
    assert_eq!(shown(&source, &key), None);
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
    let now = Instant::now();
    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = calls.clone();

    source.collect(&recent, now);
    assert!(repaints.lock().unwrap().is_empty(), "an idle Home needs no retry");
    let before = source.revision_with(&key, SIDE, now, move |path| {
        probe_calls.fetch_add(1, Ordering::Relaxed);
        FileStamp::at(path)
    });
    assert_eq!(jobs.attempts(), 1);
    assert_eq!(jobs.accepted.waiting(), 0);
    assert_eq!(*repaints.lock().unwrap(), [PROBE_RETRY], "the refused start must wake Home again");
    assert_eq!(shown(&source, &key), None);

    let early = now + PROBE_RETRY / 2;
    source.collect(&recent, early);
    assert_eq!(source.revision_with(&key, SIDE, early, FileStamp::at), before);
    assert_eq!(jobs.attempts(), 1, "a repaint before the deadline must not retry");
    assert_eq!(repaints.lock().unwrap().last(), Some(&(PROBE_RETRY / 2)));

    let due = now + PROBE_RETRY;
    source.collect(&recent, due);
    assert_eq!(jobs.attempts(), 2);
    assert_eq!(jobs.accepted.waiting(), 1);
    let later = due + PROBE_RETRY;
    source.collect(&recent, later);
    assert_eq!(source.revision_with(&key, SIDE, later, FileStamp::at), before);
    assert_eq!(jobs.attempts(), 2, "an accepted lane does not need another start");
    assert_eq!(calls.load(Ordering::Relaxed), 0, "Home never does the metadata work inline");

    assert_eq!(jobs.accepted.run_all(), 1);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    repaints.lock().unwrap().clear();
    source.collect(&recent, later);
    source.collect(&recent, later + PROBE_RETRY);
    assert!(repaints.lock().unwrap().iter().all(Duration::is_zero), "finished work must not keep a retry active");
    assert_ne!(source.revision_with(&key, SIDE, later, FileStamp::at), before);
    assert!(shown(&source, &key).is_some());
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
    let now = Instant::now();
    let calls = Arc::new(AtomicUsize::new(0));
    let probe_calls = calls.clone();
    let (events, worker_events) = mpsc::channel();
    let started = events.clone();
    let (finish, release_probe) = mpsc::channel();
    let before = source.revision_with(&key, SIDE, now, move |path| {
        probe_calls.fetch_add(1, Ordering::Relaxed);
        started.send("started").unwrap();
        release_probe.recv().unwrap();
        FileStamp::at(path)
    });

    assert_eq!(calls.load(Ordering::Relaxed), 0);
    let accepted = jobs.clone();
    let worker = std::thread::spawn(move || {
        let count = accepted.accepted.run_all();
        let _ = events.send("finished");
        count
    });
    assert_eq!(worker_events.recv().unwrap(), "started", "the worker runs the probe");
    let in_flight = now + PROBE_RETRY;
    repaints.lock().unwrap().clear();
    source.collect(&recent, in_flight);
    assert_eq!(source.revision_with(&key, SIDE, in_flight, FileStamp::at), before);
    assert_eq!(jobs.attempts(), 1, "a running probe needs no second lane");
    assert!(repaints.lock().unwrap().is_empty(), "a running probe will wake Home when it finishes");

    let other_calls = Arc::new(AtomicUsize::new(0));
    let counter = other_calls.clone();
    let other_before = source.revision_with(&other_key, SIDE, in_flight, move |path| {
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
    assert_eq!(shown(&source, &key), None, "canceled work must not restore the removed entry");
    assert_ne!(source.revision_with(&other_key, SIDE, retry_at, FileStamp::at), other_before);
    assert!(shown(&source, &other_key).is_some());
    assert_eq!(jobs.attempts(), 4, "collecting the result needs no more starts");
}
