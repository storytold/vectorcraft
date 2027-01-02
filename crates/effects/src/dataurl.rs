//! What kind of `data:` URL a link in SVG is, read as the URL Standard reads it
//! (<https://url.spec.whatwg.org/#url-parsing>): spaces before the scheme, tabs and line breaks
//! anywhere and the scheme's letter case don't matter.

use std::borrow::Cow;
use std::collections::TryReserveError;

/// The raster image types SVG filters and SVG glyphs may hold: PNG, JPEG, GIF and WebP.
const RASTER_TYPES: [&str; 5] = ["image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp"];

/// What follows the scheme of link `v` when that is `data`. Reads no further than the scheme, so a
/// long text can be asked about at each of its links.
fn after_scheme(v: &str) -> Option<&str> {
    let v = v.trim_start_matches(|c| c <= ' ');
    let mut bytes = v.bytes();
    let mut read = bytes.by_ref().filter(|b| !matches!(b, b'\t' | b'\n' | b'\r'));
    let data = b"data:".iter().all(|c| read.next().is_some_and(|b| b.eq_ignore_ascii_case(c)));
    if data { v.get(v.len() - bytes.len()..) } else { None }
}

/// Is the scheme of link `v` `data`?
pub fn is_data_url(v: &str) -> bool {
    after_scheme(v).is_some()
}

/// Is link `v` a `data:` URL typed as a PNG, JPEG, GIF or WebP image? One without the comma ahead of
/// its data (<https://fetch.spec.whatwg.org/#data-urls>) is none. Reads up to that comma, once.
pub fn is_raster_data_url(v: &str) -> bool {
    let Some(rest) = after_scheme(v) else { return false };
    // A `#` ends the URL's data.
    let Some((header, _)) = rest.split_once([',', '#']).filter(|(header, _)| rest[header.len()..].starts_with(',')) else { return false };
    let media = without_breaks(header.split(';').next().unwrap_or_default());
    let media = media.trim_matches(' ');
    RASTER_TYPES.iter().any(|t| t.eq_ignore_ascii_case(media))
}

/// URL `v` without its tabs and line breaks, which mean nothing in a URL and which XML reads back
/// as spaces when they are written as they are.
pub fn without_breaks(v: &str) -> String {
    v.replace(['\t', '\n', '\r'], "")
}

/// URL `v` for a reader that ignores tabs and line breaks between characters, but not inside a percent
/// escape: a copy without them, as [`without_breaks`] makes it, when an escape holds one. Fails when there isn't the
/// memory for the copy.
pub fn with_whole_escapes(v: &str) -> Result<Cow<'_, str>, TryReserveError> {
    let is_break = |b: &u8| matches!(b, b'\t' | b'\n' | b'\r');
    let bytes = v.as_bytes();
    let is_split = |at: usize| bytes.get(at + 1..).is_some_and(|rest| rest.iter().take(2).any(is_break));
    if !v.match_indices('%').any(|(at, _)| is_split(at)) {
        return Ok(v.into());
    }
    let mut whole = String::new();
    whole.try_reserve_exact(v.len())?;
    whole.extend(v.split(['\t', '\n', '\r']));
    Ok(whole.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a break inside an escape takes a copy of the URL.
    #[test]
    fn a_break_inside_an_escape_is_taken_out() {
        for (url, whole) in [
            ("data:,%\t69", Some("data:,%69")),
            ("data:,%6\n9", Some("data:,%69")),
            ("data:,a\r%\n\t6\r9", Some("data:,a%69")),
            ("data:,%69\t%6A\nb", None),
            ("data:,a\tb", None),
            ("data:,100%", None),
            ("data:,%6", None),
            ("data:,%é\t", None),
        ] {
            let read = with_whole_escapes(url).unwrap();
            assert_eq!((matches!(read, Cow::Owned(_)), &*read), (whole.is_some(), whole.unwrap_or(url)), "{url:?}");
        }
    }

    #[test]
    fn a_data_url_is_told_as_the_url_standard_reads_it() {
        // The link, whether its scheme is `data`, and whether it is a raster image's data URL.
        for (link, data, raster) in [
            ("data:image/png;base64,AAAA", true, true),
            ("  DATA:IMAGE/JPEG,x", true, true),
            ("da\tta:image/jpg,x", true, true),
            ("\nd\r\na\tta\n:image/gif,x", true, true),
            ("data:im\nage/we\tbp;x=y;base64,AAAA", true, true),
            ("data: image/png ;base64,AAAA", true, true),
            ("da\tta:image/svg+xml,x", true, false),
            ("data:image/tiff,x", true, false),
            ("data:application/gzip;base64,H4sI", true, false),
            ("data:text/plain,image/png", true, false),
            ("data:text/html;image/png,x", true, false),
            ("data:;base64,AAAA", true, false),
            ("data:,", true, false),
            ("data:image/png", true, false),
            ("data:image/png#,x", true, false),
            ("data:image/png;#,x", true, false),
            ("java\tscript:data:image/png,x", false, false),
            ("java\nscript:x()", false, false),
            ("fi\tle:///data:image/png,x", false, false),
            ("https://example.com/data:image/png,x", false, false),
            ("da ta:image/png,x", false, false),
            ("\u{a0}data:image/png,x", false, false),
            ("data", false, false),
            ("da\t", false, false),
            ("photo.png", false, false),
            ("#data:", false, false),
            ("", false, false),
        ] {
            assert_eq!((is_data_url(link), is_raster_data_url(link)), (data, raster), "{link:?}");
        }
    }
}
