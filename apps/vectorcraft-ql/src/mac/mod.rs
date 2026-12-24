//! The extensions' Objective-C side (macOS only): a `QLThumbnailProvider` subclass
//! ([`thumbnail::ThumbnailProvider`]) and a data-based `QLPreviewProvider` subclass
//! ([`preview::PreviewProvider`]), written with objc2, and the executable's entry point
//! ([`run`]), which hands control to Foundation's `NSExtensionMain` as an app extension's `main`
//! does.
//!
//! Defining Objective-C classes, calling framework functions and handing pointers to Quick Look's
//! completion blocks needs `unsafe` (as `apps/vectorcraft/src/open_documents.rs` does for AppKit):
//! hence this module's `unsafe_code` allowance. Every call into the read path runs under
//! [`guarded`], so a bug there becomes an error for Quick Look (Finder shows the document icon)
//! rather than a panic unwinding into Objective-C.
#![allow(unsafe_code)]

pub mod preview;
pub mod thumbnail;

use std::ffi::{CString, c_char, c_int};
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;
use std::process::ExitCode;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread as _, ClassType as _};
use objc2_foundation::{NSDictionary, NSError, NSErrorUserInfoKey, NSLocalizedDescriptionKey, NSString, NSURL};

use vectorcraft_quicklook::{QuickLookError, Result};

/// Which extension an executable is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extension {
    Thumbnail,
    Preview,
}

/// The `NSError` domain of the errors the extensions give Quick Look.
pub const ERROR_DOMAIN: &str = "ai.storyteller.vectorcraft.quicklook";

#[link(name = "Foundation", kind = "framework")]
// SAFETY: The system exports NSExtensionMain with this C ABI.
unsafe extern "C" {
    /// Foundation's entry point for app extensions: it reads the bundle's `NSExtension`
    /// dictionary, instantiates `NSExtensionPrincipalClass` and serves Quick Look's requests. It
    /// doesn't return while the extension runs.
    fn NSExtensionMain(argc: c_int, argv: *mut *mut c_char) -> c_int;
}

/// The extension executable's `main`: register the principal class (named in the bundle's
/// Info.plist), then run `NSExtensionMain` with the process's arguments.
pub fn run(which: Extension) -> ExitCode {
    // Registers the class with the Objective-C runtime, where NSExtensionMain looks it up by name.
    let _ = match which {
        Extension::Thumbnail => thumbnail::ThumbnailProvider::class(),
        Extension::Preview => preview::PreviewProvider::class(),
    };
    // An argument with a NUL byte can't be passed on: leave it out.
    let mut args: Vec<Vec<u8>> = std::env::args_os().filter_map(|arg| CString::new(arg.into_vec()).ok().map(CString::into_bytes_with_nul)).collect();
    let mut argv: Vec<*mut c_char> = args.iter_mut().map(|arg| arg.as_mut_ptr().cast()).collect();
    argv.push(std::ptr::null_mut());
    let argc = c_int::try_from(args.len()).unwrap_or(0);
    // SAFETY: argv holds `argc` NUL-terminated strings, then a null pointer, as C's `main` gets
    // them; `args` outlives the call.
    let code = unsafe { NSExtensionMain(argc, argv.as_mut_ptr()) };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// `f`, with a panic (a bug) turned into an error.
pub(crate) fn guarded<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|_| QuickLookError::Read("internal preview error".into()))?
}

/// The `NSError` Quick Look gets for `e`: its code and message ([`ERROR_DOMAIN`]).
pub(crate) fn ns_error(e: &QuickLookError) -> Retained<NSError> {
    let message: Retained<AnyObject> = Retained::into_super(Retained::into_super(NSString::from_str(&e.to_string())));
    // SAFETY: NSLocalizedDescriptionKey is a constant NSString Foundation exports.
    let key: &NSErrorUserInfoKey = unsafe { NSLocalizedDescriptionKey };
    let info = NSDictionary::<NSErrorUserInfoKey, AnyObject>::from_retained_objects(&[key], &[message]);
    // SAFETY: the user info maps an NSString key to an NSString, as NSError expects.
    let code = match e {
        QuickLookError::FinderReadLimit => 2,
        QuickLookError::NoPreview => 3,
        _ => 1,
    };
    unsafe { NSError::initWithDomain_code_userInfo(NSError::alloc(), &NSString::from_str(ERROR_DOMAIN), code, Some(&info)) }
}

/// The path of a `file:` URL.
pub(crate) fn file_path(url: &NSURL) -> Result<PathBuf> {
    url.to_file_path().ok_or_else(|| QuickLookError::Read("the request has no file path".into()))
}
