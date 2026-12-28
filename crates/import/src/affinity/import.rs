use vectorcraft_doc::source::Source;

use super::{Builder, Document, Result, err, raster_doc};
use crate::ranges::Ranges;

/// What an Affinity file opened as.
pub struct Imported {
    /// The art, or the file's embedded preview.
    pub doc: Document,
    /// What was left out or changed, and why only the preview reads.
    pub warnings: Vec<String>,
    /// Only the embedded preview: never placed, used as a template or mined for styles.
    pub preview_only: bool,
}

/// The art of the Affinity document `file`, which is named `name`, or its preview when only that reads.
/// The parts of the file that neither uses are not read.
pub fn import(name: &str, file: Source<'_>) -> Result<Imported> {
    let ranges = Ranges::new(file);
    let read = vectorcraft_affinity::read_from(&ranges, vectorcraft_affinity::Limits::default());
    ranges.check()?;
    match read {
        Ok(d) => {
            let mut b = Builder::new(72.0 / d.dpi);
            b.document(&d)?;
            b.doc.limit_depth_noting(&mut b.warnings);
            let mut warnings = d.warnings.iter().map(|w| format!("Affinity: not imported or approximated: {w}.")).collect::<Vec<_>>();
            warnings.extend(b.warnings.iter().map(|w| format!("Affinity: {w}.")));
            Ok(Imported { doc: b.doc, warnings, preview_only: false })
        }
        Err(native) => {
            let (doc, w) = preview(name, &ranges, &native)?;
            Ok(Imported { doc, warnings: vec![w], preview_only: true })
        }
    }
}

/// The embedded preview, for files whose native document can't be read.
fn preview(name: &str, file: &Ranges<'_>, native: &vectorcraft_affinity::Error) -> Result<(Document, String)> {
    let read = vectorcraft_affinity::preview_from(file);
    file.check()?;
    let p = read.map_err(|e| err(format!("{native}; its embedded preview can't be read either ({e})")))?;
    // `raster_doc` normally probes PNG dimensions and keeps its encoded bytes. Verify this
    // untrusted preview's complete pixels first, so corrupt data cannot create a blank image.
    let mut opts = craft_image_codecs::DecodeOptions::default();
    opts.limits.max_width = 4096;
    opts.limits.max_height = 4096;
    opts.limits.max_alloc = 128 << 20;
    let _pixels = craft_image_codecs::decode_as_with(craft_image_codecs::Format::Png, &p.png, &opts).map_err(err)?;
    let d = raster_doc(name, &p.png)?;
    Ok((
        d,
        format!(
            "The native Affinity document could not be read ({native}). Opened only its embedded {}×{} PNG preview, which may be smaller than the document: no layers, vectors, text or pages. Save a new copy; the Affinity source cannot be saved back. Export SVG or PDF from Affinity for editable vectors.",
            p.width, p.height
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::cancel::{CancelToken, scope};
    use vectorcraft_engine_base::EngineError;

    /// Neither read of a file that can't be read gives the preview or the message of the reader.
    #[test]
    fn a_source_that_isnt_read_gives_its_own_error() {
        let file = vectorcraft_affinity::synth::container(&[], None);
        let token = CancelToken::new();
        token.cancel();
        let document = scope(&token, None, || import("art.af", Source::Borrowed(&file)).map(|i| i.preview_only));
        assert!(matches!(document, Err(EngineError::Cancelled)), "{document:?}");
        let native = vectorcraft_affinity::Error::Malformed("no document");
        let shown = scope(&token, None, || preview("art.af", &Ranges::new(Source::Borrowed(&file)), &native).map(|(_, w)| w));
        assert!(matches!(shown, Err(EngineError::Cancelled)), "{shown:?}");
    }
}
