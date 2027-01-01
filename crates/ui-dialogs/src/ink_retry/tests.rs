use super::*;

/// A picture without an image is made again after [`INKS_RETRY_SECS`], as often as it still
/// lacks the image, and keeps its revision once it has it.
#[test]
fn a_picture_is_made_again_until_it_has_the_image() {
    let mut pictures = Pictures::default();
    let id = 7;
    pictures.note(id, false, Some(1.0));
    assert_eq!(pictures.tries(id, 1.0, 0.0), (0, None), "it lacks nothing");
    // Made off the UI thread: the wait starts when it is asked for.
    pictures.note(id, true, None);
    assert_eq!(pictures.tries(id, 5.0, 0.0), (0, Some(INKS_RETRY_SECS)));
    assert_eq!(pictures.tries(id, 5.0 + INKS_RETRY_SECS / 2.0, 0.0), (0, Some(INKS_RETRY_SECS / 2.0)));
    assert_eq!(pictures.tries(id, 5.0 + INKS_RETRY_SECS, 0.0), (1, None), "made again");
    assert_eq!(pictures.tries(id, 50.0, 0.0), (1, None), "once");
    // Made on the UI thread, still without the image.
    pictures.note(id, true, Some(50.0));
    assert_eq!(pictures.tries(id, 50.0 + INKS_RETRY_SECS, 0.0), (2, None));
    pictures.note(id, false, Some(53.0));
    assert_eq!(pictures.tries(id, 500.0, 0.0), (2, None), "the picture with the image stays");
}

/// Pictures forgotten for want of room, one never made again and one made again twice, are taken
/// for changed, so those still shown are made again.
#[test]
fn a_forgotten_picture_is_made_again() {
    let mut pictures = Pictures::default();
    pictures.note(1, true, Some(0.0));
    pictures.note(2, true, Some(0.0));
    assert_eq!(pictures.tries(2, INKS_RETRY_SECS, 0.0), (1, None));
    pictures.note(2, true, Some(10.0));
    assert_eq!(pictures.tries(2, 10.0 + INKS_RETRY_SECS, 0.0), (2, None));
    for id in 3..=MAX_REMEMBERED as u64 + 1 {
        pictures.note(id, true, Some(20.0));
    }
    assert_eq!(pictures.known.len(), 1, "the rest are forgotten");
    assert_eq!(pictures.tries(1, 20.0, 0.0).0, 3, "not the first making, which was without the image");
    assert_eq!(pictures.tries(2, 20.0, 0.0).0, 3, "nor the third");
    pictures.note(1, true, Some(20.0));
    assert_eq!(pictures.tries(1, 20.0 + INKS_RETRY_SECS, 0.0), (4, None), "and again while it lacks the image");
}

/// Notes more new pictures without an image than are remembered, so that all are forgotten.
fn forget_all(pictures: &mut Pictures) {
    let from = pictures.first * 10_000 + 100;
    for id in from..=from + MAX_REMEMBERED as u64 {
        pictures.note(id, true, Some(10.0));
    }
}

/// A picture that is forgotten while it shows without its image is tried again when making it again fails, also when
/// it is forgotten once more meanwhile, or all are forgotten again before it is used. One that had its images, or was
/// never made without one, isn't.
#[test]
fn a_forgotten_picture_that_could_not_be_made_again_is_tried_again() {
    let mut pictures = Pictures::default();
    let lacking = Lacking { since: Some(20.0), wait: INKS_RETRY_SECS, slow: false };
    let [shown, being_made, complete, never_made, unused] = [1, 2, 3, 4, 5];
    for id in [shown, being_made, complete, unused] {
        pictures.note(id, true, Some(0.0));
    }
    pictures.note(complete, false, Some(1.0));
    forget_all(&mut pictures);
    assert!([shown, being_made, complete, unused].iter().all(|id| !pictures.known.contains_key(id)), "all are forgotten");
    assert!(pictures.note_failed(being_made, lacking), "it was being made when it was forgotten");
    for id in [complete, never_made] {
        pictures.tries(id, 20.0, 0.0);
        assert!(!pictures.note_failed(id, lacking), "{id}: it doesn't show without an image");
    }
    let (again, _) = pictures.tries(shown, 20.0, 0.0);
    forget_all(&mut pictures);
    assert!(pictures.note_failed(shown, lacking), "it was forgotten twice");
    assert!(pictures.note_failed(unused, lacking), "all were forgotten twice before it was used");
    let (failed, left) = pictures.tries(shown, 20.0, 0.0);
    assert!(failed > again, "{failed} is a later making than {again}");
    assert_eq!(left, Some(INKS_RETRY_SECS));
    assert_eq!(pictures.tries(shown, 20.0 + INKS_RETRY_SECS, 0.0), (failed + 1, None));
    pictures.note(shown, false, Some(30.0));
    assert!(!pictures.note_failed(shown, lacking), "the one shown has its images");
}

/// The ids of forgotten pictures stay within their limit, and those forgotten last are kept.
#[test]
fn the_ids_of_forgotten_pictures_stay_within_their_limit() {
    let mut pictures = Pictures::default();
    for _ in 0..=MAX_FORGOTTEN / MAX_REMEMBERED {
        forget_all(&mut pictures);
        assert!((1..=MAX_FORGOTTEN).contains(&pictures.forgotten.len()), "{}", pictures.forgotten.len());
    }
    assert!(pictures.forgotten.len() < MAX_FORGOTTEN / 2, "only those forgotten last are left: {}", pictures.forgotten.len());
}

/// Two stores that keep a picture under one key each make their own again.
#[test]
fn a_picture_of_one_store_does_not_stop_the_other_stores_retry() {
    let ctx = egui::Context::default();
    let lacking = KeptPicture::new(&ctx, "ink-retry-test-a", 1);
    let whole = KeptPicture::new(&ctx, "ink-retry-test-b", 1);
    with_pictures(|pictures| pictures.note(lacking.id, true, Some(0.0)));
    whole.draw(|| ());
    let first = tries_shown(&ctx, lacking.id, 0.0);
    assert_ne!(tries_shown(&ctx, lacking.id, INKS_RETRY_SECS), first);
}

/// Slow pictures share a viewport's rest. Ordinary pictures wait from their own completion.
#[test]
fn a_slow_picture_is_made_again_less_often() {
    let mut pictures = Pictures::default();
    let ctx = egui::Context::default();
    let frame = 10.0;
    let rest = with_pace(&ctx, |pace| {
        assert_eq!(pace.since_first(frame, 1000.0), 0.0);
        let elapsed = pace.since_first(frame, 5500.0);
        assert_eq!(elapsed, 4.5);
        pictures.note_made(7, Some(Lacking::in_frame(frame, elapsed, 0.5, REST)));
        pictures.note_made(8, Some(Lacking::in_frame(frame, elapsed, 0.5, ORDINARY_REST)));
        assert_eq!(pace.rest_after(frame + elapsed, 0.5), frame + 9.5);

        let elapsed = pace.since_first(frame, 6500.0);
        assert_eq!(elapsed, 5.5);
        pictures.note_made(9, Some(Lacking::in_frame(frame, elapsed, 1.0, REST)));
        pace.rest_after(frame + elapsed, 1.0)
    });
    assert_eq!(rest, frame + 19.5);
    assert_eq!(pictures.tries(8, frame + 4.5, rest), (0, Some(0.5)));
    assert_eq!(pictures.tries(8, frame + 5.0, rest), (1, None));
    for id in [7, 9] {
        assert!(pictures.lacks(id));
        assert_eq!(pictures.tries(id, frame + 9.5, rest), (0, Some(10.0)));
        assert_eq!(pictures.tries(id, rest, rest), (1, None));
        assert!(!pictures.lacks(id));
    }

    let viewport_id = egui::ViewportId::from_hash_of("ink-retry-test-other-viewport");
    let mut input = egui::RawInput { viewport_id, ..Default::default() };
    input.viewports.entry(viewport_id).or_default();
    let other_viewport = ctx.run_ui(input, |_| {
        let other_rest = with_pace(&ctx, |pace| {
            assert_eq!(pace.since_first(frame, 1000.0), 0.0);
            pace.rests_until
        });
        pictures.note_made(10, Some(Lacking::in_frame(frame, 0.0, 0.0, REST)));
        assert_eq!(pictures.tries(10, frame + INKS_RETRY_SECS, other_rest), (1, None));
    });
    other_viewport.drop_without_applying_deltas();
    with_pace(&ctx, |pace| {
        assert_eq!(pace.rests_until, rest);
        assert_eq!(pace.since_first(frame + 1.0, 7000.0), 0.0);
        assert_eq!(pace.rests_until, rest);
        // A clock that goes back began anew, and nothing of it rests.
        assert_eq!(pace.since_first(1.0, 8000.0), 0.0);
        assert_eq!(pace.rests_until, 0.0);
    });

    assert_eq!(wait_after(0.01, REST), INKS_RETRY_SECS);
    assert_eq!(wait_after(3.0, ORDINARY_REST), 3.0);
    assert_eq!(wait_after(3.0, REST), 30.0);
    let ordinary = Lacking::in_frame(frame, 3.0, 3.0, ORDINARY_REST);
    assert_eq!(ordinary.wait, 6.0);
}

/// An earlier viewport clock starts the wait at its current time and keeps that start.
#[test]
fn a_picture_wait_starts_at_the_earlier_viewports_clock() {
    let mut pictures = Pictures::default();
    pictures.note(7, true, Some(50.0));
    let now = 5.0;
    assert_eq!(pictures.tries(7, now, 0.0), (0, Some(INKS_RETRY_SECS)));
    assert_eq!(pictures.tries(7, now + 0.5, 0.0), (0, Some(INKS_RETRY_SECS - 0.5)));
    assert_eq!(pictures.tries(7, now + INKS_RETRY_SECS, 0.0), (1, None));
}

/// A picture shown without an image that can't be made the next time is tried again after another wait,
/// also when the job that was to make it never ran. One that has its images, or was never made, isn't.
#[test]
fn a_picture_that_could_not_be_made_again_is_tried_again() {
    let ctx = egui::Context::default();
    let kept = KeptPicture::new(&ctx, "ink-retry-test-failed", 1);
    let draw = |made: Result<u8, &'static str>| kept.try_draw_slow(|| made);
    let lacks = || with_pictures(|pictures| pictures.lacks(kept.id));
    assert_eq!(draw(Err("no page")), Err("no page"));
    assert!(!lacks(), "no picture is shown");
    testing::lacks_image("ink-retry-test-failed", 1);
    let mut tries = tries_shown(&ctx, kept.id, 0.0);
    let failures: [(&str, &dyn Fn()); 3] = [
        ("on the interface's thread", &|| assert_eq!(draw(Err("no page")), Err("no page"))),
        ("in a job", &|| assert_eq!(kept.job().try_make(|| Err::<u8, _>("no page")), Err("no page"))),
        ("in a job that is dropped", &|| drop(kept.job())),
    ];
    for (hour, (how, fail)) in failures.into_iter().enumerate() {
        // The wait after a job starts when the picture is next asked for.
        let now = hour as f64 * 3600.0;
        tries_shown(&ctx, kept.id, now);
        let again = tries_shown(&ctx, kept.id, now + 1800.0);
        assert_eq!(again, tries + 1, "{how}: it is made again");
        assert!(!lacks(), "{how}: it is being made");
        fail();
        assert!(lacks(), "{how}: the one shown lacks its image");
        tries = again;
    }
    assert_eq!(draw(Ok(5)), Ok(5));
    assert_eq!(draw(Err("no page")), Err("no page"));
    assert!(!lacks(), "the one shown has its images");
}

/// A picture that gets its image before it was to be made again counts as another making, once, so that
/// each place that shows it without the image takes it.
#[test]
fn a_picture_completed_early_is_made_again_where_it_lacks_the_image() {
    let mut pictures = Pictures::default();
    pictures.note(7, true, Some(1.0));
    assert_eq!(pictures.tries(7, 1.5, 0.0), (0, Some(INKS_RETRY_SECS - 0.5)));
    pictures.note(7, false, Some(1.5));
    assert_eq!(pictures.tries(7, 1.5, 0.0), (1, None));
    pictures.note(7, false, Some(1.5));
    assert_eq!(pictures.tries(7, 500.0, 0.0), (1, None));
}

/// A picture that a job makes later keeps its wait until the job has made it.
#[test]
fn a_picture_left_to_a_job_is_noted_when_it_is_made() {
    let ctx = egui::Context::default();
    let kept = KeptPicture::new(&ctx, "ink-retry-test-later", 1);
    testing::lacks_image("ink-retry-test-later", 1);
    let lacks = || with_pictures(|pictures| pictures.lacks(kept.id));
    assert_eq!(draw_noted(&ctx, kept.id, ORDINARY_REST, || "job", |_| Outcome::Later), "job");
    assert!(lacks(), "nothing is made yet");
    assert_eq!(kept.job().make(|| "picture"), "picture");
    assert!(!lacks(), "the job made it");
}

/// A thumbnail without an image whose next job panics is made again after another wait.
#[test]
fn a_thumbnail_job_that_panics_during_a_retry_is_tried_again() {
    use craft::host::queue::Cancel;
    use craft::ui::primitives::textures::LoadedPicture;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    struct Thumbnail(std::cell::Cell<bool>);

    impl ThumbSource<u8> for Thumbnail {
        /// Returns the thumbnail source's fixed revision.
        fn revision(&self, _: &u8, _: &ThumbRequest) -> Revision {
            Revision::of(&"panic during retry")
        }

        /// Returns a job that panics on the first call and yields a blank picture afterward.
        fn render(&self, _: &u8, _: &ThumbRequest) -> ThumbRender {
            let panics = self.0.replace(false);
            ThumbRender::Later(Box::new(move |_| {
                assert!(!panics, "the retry panics");
                Ok(LoadedPicture::Blank)
            }))
        }
    }

    let ctx = egui::Context::default();
    let thumbnail = Thumbnail(std::cell::Cell::new(true));
    let source = InkRetry::new(&ctx, "ink-retry-test-panic", &thumbnail);
    let request = ThumbRequest::for_cell(24.0, 1.0);
    let key = 1;
    let id = source.id(&key, thumbnail.revision(&key, &request), &request);
    with_pictures(|pictures| pictures.note(id, true, Some(0.0)));
    let first = source.revision_at(&key, &request, 0.0);
    let retry = source.revision_at(&key, &request, INKS_RETRY_SECS);
    assert_ne!(retry, first);
    let ThumbRender::Later(job) = source.render(&key, &request) else { panic!("a thumbnail job") };
    assert!(catch_unwind(AssertUnwindSafe(|| job(&Cancel::new()))).is_err());
    let now = INKS_RETRY_SECS + 1.0;
    assert_eq!(source.revision_at(&key, &request, now), retry);
    let again = source.revision_at(&key, &request, now + INKS_RETRY_SECS);
    assert_ne!(again, retry);
    let ThumbRender::Later(job) = source.render(&key, &request) else { panic!("another thumbnail job") };
    assert!(matches!(job(&Cancel::new()), Ok(LoadedPicture::Blank)));
}
