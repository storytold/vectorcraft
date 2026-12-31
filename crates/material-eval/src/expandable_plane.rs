use craft_texture::Image;
pub(crate) use materialcraft_nodes::image_storage::pixel_allocation as allocation;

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
