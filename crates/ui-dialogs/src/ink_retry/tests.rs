use super::*;

/// A picture without an image is made again after [`INKS_RETRY_SECS`], as often as it still
/// lacks the image, and keeps its revision once it has it.
#[test]
fn a_picture_is_made_again_until_it_has_the_image() {
    let mut pictures = Pictures::default();
    let id = 7;
    pictures.note(id, false, Some(1.0));
    assert_eq!(pictures.tries(id, 1.0), (0, None), "it lacks nothing");
    // Made off the UI thread: the wait starts when it is asked for.
    pictures.note(id, true, None);
    assert_eq!(pictures.tries(id, 5.0), (0, Some(INKS_RETRY_SECS)));
    assert_eq!(pictures.tries(id, 5.0 + INKS_RETRY_SECS / 2.0), (0, Some(INKS_RETRY_SECS / 2.0)));
    assert_eq!(pictures.tries(id, 5.0 + INKS_RETRY_SECS), (1, None), "made again");
    assert_eq!(pictures.tries(id, 50.0), (1, None), "once");
    // Made on the UI thread, still without the image.
    pictures.note(id, true, Some(50.0));
    assert_eq!(pictures.tries(id, 50.0 + INKS_RETRY_SECS), (2, None));
    pictures.note(id, false, Some(53.0));
    assert_eq!(pictures.tries(id, 500.0), (2, None), "the picture with the image stays");
}

/// Pictures forgotten for want of room, one never made again and one made again twice, are taken
/// for changed, so those still shown are made again.
#[test]
fn a_forgotten_picture_is_made_again() {
    let mut pictures = Pictures::default();
    pictures.note(1, true, Some(0.0));
    pictures.note(2, true, Some(0.0));
    assert_eq!(pictures.tries(2, INKS_RETRY_SECS), (1, None));
    pictures.note(2, true, Some(10.0));
    assert_eq!(pictures.tries(2, 10.0 + INKS_RETRY_SECS), (2, None));
    for id in 3..=MAX_REMEMBERED as u64 + 1 {
        pictures.note(id, true, Some(20.0));
    }
    assert_eq!(pictures.known.len(), 1, "the rest are forgotten");
    assert_eq!(pictures.tries(1, 20.0).0, 3, "not the first making, which was without the image");
    assert_eq!(pictures.tries(2, 20.0).0, 3, "nor the third");
    pictures.note(1, true, Some(20.0));
    assert_eq!(pictures.tries(1, 20.0 + INKS_RETRY_SECS), (4, None), "and again while it lacks the image");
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
