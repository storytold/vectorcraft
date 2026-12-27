const DRAWN: Rect = Rect::new(240.0, 220.0, 260.0, 280.0);

#[track_caller]
fn assert_box(at: Rect, want: Rect, why: &str) {
    assert!(is_box(at, want), "{why}: {at:?}, not {want:?}");
}
