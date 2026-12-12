//! Home shows the previews already embedded in recent native files.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use craft::platform::watch::FileStamp;
use craft::ui::primitives::textures::{LoadedPicture, Revision, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::shell::{RecentFile, ThumbKey};

/// The same on-disk limit as the file manager's thumbnail command.
const MAX_FILE: u64 = 256 << 20;
type Stamps = HashMap<PathBuf, Option<FileStamp>>;

pub(super) struct RecentPreviews {
    ctx: egui::Context,
    pub(super) thumbnails: Thumbnails<ThumbKey>,
}

impl RecentPreviews {
    pub(super) fn new(ctx: &egui::Context, recent: &[RecentFile]) -> Self {
        let thumbnails = Thumbnails::in_context(ctx, "vectorcraft.home.recent-previews", ThumbnailOptions::new().lanes(1));
        let source = Self { ctx: ctx.clone(), thumbnails };
        if !craft::ui::runtime::measure::active(ctx) {
            let paths: HashSet<_> = recent.iter().map(|file| file.path.as_path()).collect();
            let removed = source.with_stamps(|stamps| {
                let count = stamps.len();
                stamps.retain(|path, _| paths.contains(path.as_path()));
                stamps.len() != count
            });
            if removed {
                source.thumbnails.retain(ctx, |key| matches!(key, ThumbKey::Recent(path) if paths.contains(path.as_path())));
            }
        }
        source
    }

    fn with_stamps<R>(&self, f: impl FnOnce(&mut Stamps) -> R) -> R {
        self.ctx.data_mut(|data| f(data.get_temp_mut_or_default::<Stamps>(egui::Id::new("vectorcraft.home.preview-stamps"))))
    }
}

fn native_path(key: &ThumbKey) -> Option<&Path> {
    let ThumbKey::Recent(path) = key else { return None };
    let ext = path.extension()?.to_str()?;
    vectorcraft_format::is_native_ext(ext).then_some(path.as_path())
}

impl ThumbSource<ThumbKey> for RecentPreviews {
    fn revision(&self, key: &ThumbKey, _: &ThumbRequest) -> Revision {
        let Some(path) = native_path(key) else { return Revision::default() };
        if craft::ui::runtime::measure::active(&self.ctx) {
            return Revision::default();
        }
        let stamp = FileStamp::at(path);
        let previous = self.with_stamps(|stamps| stamps.insert(path.to_path_buf(), stamp));
        if previous.is_some_and(|previous| previous != stamp) {
            // The store would otherwise show the old picture while its replacement loads.
            self.thumbnails.retain(&self.ctx, |stored| stored != key);
        }
        Revision::of(&stamp)
    }

    fn render(&self, key: &ThumbKey, request: &ThumbRequest) -> ThumbRender {
        let Some(path) = native_path(key) else { return ThumbRender::Blank };
        let Some(stamp) = self.with_stamps(|stamps| stamps.get(path).copied().flatten()) else { return ThumbRender::Blank };
        let path = path.to_path_buf();
        let side = f64::from(request.side);
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() || FileStamp::at(&path) != Some(stamp) {
                return Ok(LoadedPicture::Blank);
            }
            let picture = vectorcraft_quicklook::read_file(&path, MAX_FILE).and_then(|bytes| vectorcraft_quicklook::thumbnail(&bytes, side, side));
            let Ok(picture) = picture else { return Ok(LoadedPicture::Blank) };
            if cancel.is_cancelled() || FileStamp::at(&path) != Some(stamp) || !picture.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0) {
                return Ok(LoadedPicture::Blank);
            }
            Ok(LoadedPicture::Image(egui::ColorImage::from_rgba_unmultiplied([picture.width as usize, picture.height as usize], &picture.rgba)))
        }))
    }
}

#[cfg(test)]
mod tests;
