use crate::FormatError;
use craft_texture::Image;
use materialcraft_core::{Package, ResourceBytes};
use materialcraft_nodes::BitmapColorSpace;
use materialcraft_nodes::image_storage::ImageStorage;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// Bytes of decoded pictures that are kept for the next node that uses them.
const KEPT_BYTES: usize = 128 << 20;

#[derive(Default)]
struct Kept {
    images: HashMap<(u64, BitmapColorSpace), Image>,
    bytes: usize,
}

/// Decodes the pictures of a package and of the packages it depends on.
pub(crate) struct Pictures<'a> {
    files: HashMap<String, &'a ResourceBytes>,
    kept: Mutex<Kept>,
    pixels: &'a AtomicU64,
    cancel: Option<&'a AtomicBool>,
    over_limit: AtomicBool,
    failed: Mutex<BTreeSet<String>>,
}

impl<'a> Pictures<'a> {
    pub(crate) fn new(package: &'a Package, pixels: &'a AtomicU64, cancel: Option<&'a AtomicBool>) -> Self {
        let mut files = HashMap::new();
        for resource in &package.resources {
            files.entry(resource.name.clone()).or_insert(&resource.bytes);
        }
        for (file, package) in &package.dependencies {
            for resource in &package.resources {
                files.entry(format!("{file}\0{}", resource.name)).or_insert(&resource.bytes);
            }
        }
        Self { files, kept: Mutex::default(), pixels, cancel, over_limit: AtomicBool::new(false), failed: Mutex::default() }
    }

    /// A message for each picture of the file that could not be decoded.
    pub(crate) fn into_failed(self) -> BTreeSet<String> {
        self.failed.into_inner().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a picture had more pixels than were left.
    pub(crate) fn over_limit(&self) -> bool {
        self.over_limit.load(Ordering::Relaxed)
    }

    pub(crate) fn decode(&self, requested: &str) -> Option<Image> {
        if self.over_limit() || self.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return None;
        }
        let (name, space) = BitmapColorSpace::split_resource_key(requested);
        let bytes = self.files.get(name)?;
        let key = (bytes.content_hash(), space);
        if let Some(image) = self.kept.lock().unwrap_or_else(PoisonError::into_inner).images.get(&key) {
            return Some(image.clone());
        }

        let image = match crate::image::decode(bytes.as_slice(), space, self.pixels.load(Ordering::Relaxed)) {
            Ok(image) => image,
            Err(FormatError::TooManyPixels) => {
                self.over_limit.store(true, Ordering::Relaxed);
                return None;
            }
            Err(error) => {
                let name = name.rsplit('\0').next().unwrap_or(name);
                self.failed.lock().unwrap_or_else(PoisonError::into_inner).insert(format!("The picture `{name}` was not read: {error}"));
                return None;
            }
        };
        let pixels = u64::from(image.width()) * u64::from(image.height());
        if self.pixels.try_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(pixels)).is_err() {
            self.over_limit.store(true, Ordering::Relaxed);
            return None;
        }

        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let size = image.float_plane_bytes();
        if kept.bytes.saturating_add(size) <= KEPT_BYTES && kept.images.insert(key, image.clone()).is_none() {
            kept.bytes += size;
        }
        Some(image)
    }
}
