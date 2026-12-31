use craft_texture::Image;
pub(crate) use materialcraft_nodes::image_storage::pixel_allocation as allocation;

/// Borrow already-resident float samples without expanding a compact plane.
pub fn resident_floats(image: &Image) -> Option<&[f32]> {
    (!allocation(image).2).then(|| image.data())
}

pub(crate) struct ExpandablePlane {
    pub image: Image,
    pub charged: usize,
}

impl ExpandablePlane {
    pub fn growth(&self) -> (usize, bool) {
        let (_, bytes, can_grow) = allocation(&self.image);
        (bytes.saturating_sub(self.charged), can_grow)
    }
}
