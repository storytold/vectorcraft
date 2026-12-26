//! The thumbnail extension's principal class: Finder asks it for a file's thumbnail, and it
//! answers with the file's embedded preview ([`vectorcraft_quicklook::finder_thumbnail`]) drawn into Quick Look's
//! context, or with an error (Finder then shows the document icon).

use std::ptr::NonNull;

use block2::{DynBlock, RcBlock};
use objc2::define_class;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject};
use objc2_core_foundation::{CFData, CFRetained, CGFloat, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGContext, CGDataProvider, CGImage, CGImageAlphaInfo, CGInterpolationQuality,
    kCGColorSpaceSRGB,
};
use objc2_foundation::{NSError, NSObjectProtocol};
use objc2_quick_look_thumbnailing::{QLFileThumbnailRequest, QLThumbnailProvider, QLThumbnailReply};

use super::{file_path, guarded, ns_error};
use vectorcraft_quicklook::{Picture, QuickLookError, Result, finder_thumbnail};

define_class!(
    /// `NSExtensionPrincipalClass` of `VectorCraftThumbnail.appex`.
    // SAFETY: The listed class and ancestor match the framework hierarchy.
    #[unsafe(super(QLThumbnailProvider, NSObject))]
    #[name = "VCThumbnailProvider"]
    pub struct ThumbnailProvider;

    // SAFETY: The provider inherits NSObjectProtocol from its superclass.
    unsafe impl NSObjectProtocol for ThumbnailProvider {}

    impl ThumbnailProvider {
        // SAFETY: This signature matches the Quick Look request and completion block.
        #[unsafe(method(provideThumbnailForFileRequest:completionHandler:))]
        fn provide_thumbnail(&self, request: &QLFileThumbnailRequest, handler: &DynBlock<dyn Fn(*mut QLThumbnailReply, *mut NSError)>) {
            match guarded(|| reply(request)) {
                Ok(reply) => handler.call((Retained::as_ptr(&reply).cast_mut(), std::ptr::null_mut())),
                Err(e) => {
                    let error = ns_error(&e);
                    handler.call((std::ptr::null_mut(), Retained::as_ptr(&error).cast_mut()));
                }
            }
        }
    }
);

/// Finder's scale factor (2 on Retina screens), kept to a sane range.
fn scale_of(request: &QLFileThumbnailRequest) -> CGFloat {
    // SAFETY: a plain property read.
    let s = unsafe { request.scale() };
    if s.is_finite() && s > 0.0 { s.clamp(1.0, 4.0) } else { 1.0 }
}

/// The reply for `request`: the thumbnail as large as Finder asks (in pixels: its maximum size in
/// points times its scale).
fn reply(request: &QLFileThumbnailRequest) -> Result<Retained<QLThumbnailReply>> {
    // SAFETY: plain property reads.
    let (url, min, max) = unsafe { (request.fileURL(), request.minimumSize(), request.maximumSize()) };
    let path = file_path(&url)?;
    let scale = scale_of(request);
    let picture = finder_thumbnail(&path, max.width * scale, max.height * scale)?;
    let image = cg_image(&picture).ok_or_else(|| QuickLookError::BadPreview("unable to create a thumbnail image".into()))?;
    let artwork = CGSize::new(f64::from(picture.width) / scale, f64::from(picture.height) / scale);
    let size = context_size(artwork, min, max).ok_or(QuickLookError::Empty)?;
    let draw = RcBlock::new(move |cx: NonNull<CGContext>| -> Bool {
        // SAFETY: Quick Look passes the bitmap context it draws the thumbnail from.
        let cx = unsafe { cx.as_ref() };
        // The whole context, in its own coordinates (whatever scale Quick Look set up).
        let bounds = CGContext::clip_bounding_box(Some(cx));
        CGContext::clear_rect(Some(cx), bounds);
        CGContext::set_interpolation_quality(Some(cx), CGInterpolationQuality::High);
        CGContext::draw_image(Some(cx), aspect_fit(artwork, bounds), Some(&image));
        Bool::YES
    });
    // SAFETY: the block keeps the image it draws alive for as long as Quick Look keeps the block.
    Ok(unsafe { QLThumbnailReply::replyWithContextSize_drawingBlock(size, &draw) })
}

fn context_size(artwork: CGSize, min: CGSize, max: CGSize) -> Option<CGSize> {
    if !(min.width <= max.width && min.height <= max.height) {
        return None;
    }
    Some(CGSize::new(artwork.width.max(min.width).min(max.width), artwork.height.max(min.height).min(max.height)))
}

fn aspect_fit(artwork: CGSize, bounds: CGRect) -> CGRect {
    let factor = (bounds.size.width / artwork.width).min(bounds.size.height / artwork.height);
    let size = CGSize::new(artwork.width * factor, artwork.height * factor);
    let origin = CGPoint::new(bounds.origin.x + (bounds.size.width - size.width) / 2.0, bounds.origin.y + (bounds.size.height - size.height) / 2.0);
    CGRect::new(origin, size)
}

/// `p` as an sRGB Core Graphics image (straight alpha, last).
pub(crate) fn cg_image(p: &Picture) -> Option<CFRetained<CGImage>> {
    let (w, h) = (usize::try_from(p.width).ok()?, usize::try_from(p.height).ok()?);
    if p.rgba.len() != w.checked_mul(h)?.checked_mul(4)? {
        return None;
    }
    let data = CFData::from_bytes(&p.rgba);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    // SAFETY: kCGColorSpaceSRGB is a constant CFString Core Graphics exports.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))?;
    let info = CGBitmapInfo(CGImageAlphaInfo::Last.0);
    // SAFETY: the provider holds w × h pixels of 4 bytes, rows of w × 4 bytes; no decode array.
    unsafe {
        CGImage::new(w, h, 8, 32, w * 4, Some(&space), info, Some(&provider), std::ptr::null(), true, CGColorRenderingIntent::RenderingIntentDefault)
    }
}

#[cfg(test)]
mod tests {
    use super::{CGPoint, CGRect, CGSize, aspect_fit, context_size};

    // test-lint: allow never-run macOS only; CI runs tests on Linux, FreeBSD and Windows
    #[test]
    fn thin_artwork_is_centered_in_a_context_that_meets_the_minimum() {
        let art = CGSize::new(256.0, 1.0);
        let min = CGSize::new(32.0, 32.0);
        let max = CGSize::new(256.0, 128.0);
        let size = context_size(art, min, max).unwrap();
        assert!(size.width >= min.width && size.height >= min.height);
        assert!(size.width <= max.width && size.height <= max.height);
        let origin = CGPoint::new(5.0, 10.0);
        let rect = aspect_fit(art, CGRect::new(origin, size));
        assert_eq!(rect.size, art);
        assert_eq!(rect.origin.x, origin.x);
        assert_eq!(rect.origin.y - origin.y, origin.y + size.height - (rect.origin.y + rect.size.height));
    }
}
