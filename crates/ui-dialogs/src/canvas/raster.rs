//! What the dialogs and panels of this crate use of the app's `canvas::raster`.

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// The address of the words the last [`color_image_owned`] on this thread was given.
    static HANDED_OVER: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Clears what [`assert_handed_over`] checks, before the image it checks is made.
#[cfg(any(test, feature = "testing"))]
pub fn clear_handed_over() {
    HANDED_OVER.with(|p| p.set(0));
}

/// Asserts that `image` was made by [`color_image_owned`] on this thread since
/// [`clear_handed_over`], in the words it was given: the pixels were handed over, not copied.
#[cfg(any(test, feature = "testing"))]
#[track_caller]
pub fn assert_handed_over(image: &egui::ColorImage, what: &str) {
    let given = HANDED_OVER.with(std::cell::Cell::get);
    assert!(given != 0, "{what}: the image is made from words handed over");
    assert_eq!(image.pixels.as_ptr() as usize, given, "{what}: the image holds the words it was given, not a copy");
}

/// The raster `img` rendered in words ([`vectorcraft_render::Renderer::render_words`]) as an egui
/// image, in the buffer `img` holds: a word and a [`egui::Color32`] are both four bytes aligned to
/// four, so the pixels are not copied. A raster whose pixels don't match its size gives an empty
/// image of that size.
pub fn color_image_owned(img: vectorcraft_render::Rendered<Vec<u32>>) -> egui::ColorImage {
    #[cfg(any(test, feature = "testing"))]
    HANDED_OVER.with(|p| p.set(img.pixels.as_ptr() as usize));
    let size = [img.width as usize, img.height as usize];
    if size[0].saturating_mul(size[1]) == img.pixels.len() {
        let pixels: Vec<egui::Color32> = bytemuck::allocation::try_cast_vec(img.pixels).unwrap_or_else(|(_, v)| bytemuck::cast_slice(&v).to_vec());
        egui::ColorImage::new(size, pixels)
    } else {
        egui::ColorImage::new(size, vec![egui::Color32::TRANSPARENT; size[0].saturating_mul(size[1])])
    }
}
