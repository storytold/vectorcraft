//! Local regression probe. Ask the system for its best representation and require an artwork
//! thumbnail or a document icon. The deadline makes an unresponsive provider a test failure.

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod mac {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::AnyThread as _;
    use objc2_core_foundation::CGSize;
    use objc2_foundation::{NSError, NSURL};
    use objc2_quick_look_thumbnailing::{
        QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes, QLThumbnailGenerator, QLThumbnailRepresentation,
        QLThumbnailRepresentationType,
    };

    pub fn check() -> Result<(), String> {
        let mut args = std::env::args_os().skip(1);
        let usage = || "usage: ql_probe FILE thumbnail|icon".to_owned();
        let path = args.next().ok_or_else(usage)?;
        let expected = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
            Some("thumbnail") => QLThumbnailRepresentationType::Thumbnail,
            Some("icon") => QLThumbnailRepresentationType::Icon,
            _ => return Err(usage()),
        };
        if args.next().is_some() {
            return Err(usage());
        }
        let url = NSURL::from_file_path(&path).ok_or_else(|| "invalid file path".to_owned())?;
        let representations = if expected == QLThumbnailRepresentationType::Thumbnail {
            QLThumbnailGenerationRequestRepresentationTypes::Thumbnail
        } else {
            QLThumbnailGenerationRequestRepresentationTypes::All
        };
        // SAFETY: the request takes a file URL, a fixed positive size and the documented type mask.
        let request = unsafe {
            QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                QLThumbnailGenerationRequest::alloc(),
                &url,
                CGSize::new(256.0, 256.0),
                1.0,
                representations,
            )
        };
        let (send, recv) = channel();
        let done = RcBlock::new(move |representation: *mut QLThumbnailRepresentation, error: *mut NSError| {
            // SAFETY: Quick Look supplies either null or an object valid during the callback.
            let result = unsafe {
                representation
                    .as_ref()
                    .map(|reply| reply.r#type())
                    .ok_or_else(|| error.as_ref().map_or_else(|| "Quick Look returned no representation".into(), |e| e.to_string()))
            };
            let _ = send.send(result);
        });
        // SAFETY: Quick Look initializes its singleton and retains the request and block as needed.
        unsafe {
            QLThumbnailGenerator::sharedGenerator().generateBestRepresentationForRequest_completionHandler(&request, &done);
        }
        let actual = recv.recv_timeout(Duration::from_secs(30)).map_err(|e| match e {
            RecvTimeoutError::Timeout => "Quick Look did not respond within 30 seconds",
            RecvTimeoutError::Disconnected => "Quick Look dropped the completion handler",
        })??;
        if actual != expected {
            return Err(format!("expected {expected:?}, got {actual:?}"));
        }
        println!("{}: {actual:?}", std::path::Path::new(&path).display());
        Ok(())
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "macos")]
    let result = mac::check();
    #[cfg(not(target_os = "macos"))]
    let result = Err::<(), _>("ql_probe requires macOS");
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}
