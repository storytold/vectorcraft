use craft_texture::Image;
use std::sync::{Arc, Weak};

/// Weak owner, allocated pixel bytes, and whether a later float view can grow the allocation.
pub type PixelAllocation = (Weak<dyn Send + Sync>, usize, bool);

/// Storage queries for the released float-only texture library. Packed-capable releases
/// supply their own inherent `pixel_allocation` with the same contract.
pub trait ImageStorage {
    fn pixel_allocation(&self) -> PixelAllocation;
    fn float_plane_bytes(&self) -> usize;
}

impl ImageStorage for Image {
    fn pixel_allocation(&self) -> PixelAllocation {
        let data = self.shared_data();
        (Arc::downgrade(data) as Weak<dyn Send + Sync>, data.capacity() * size_of::<f32>(), false)
    }

    fn float_plane_bytes(&self) -> usize {
        // The texture constructor validates that this float layout fits in the address space
        self.width() as usize * self.height() as usize * self.channels() * size_of::<f32>()
    }
}

/// Inspect the backing store without asking a compact image for float samples.
pub fn pixel_allocation(image: &Image) -> PixelAllocation {
    image.pixel_allocation()
}
