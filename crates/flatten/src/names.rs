//! Free names for resources, and a symbol's options.

use vectorcraft_doc::{Document, SymbolExportType, SymbolNineSlice, SymbolRegistration};

use crate::symbols::{set_natural_size, stored_natural_size};

/// A symbol's Symbol Options, which its document keeps by symbol name: copied with the symbol and
/// given to it under the name pasting adds it as.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolOptions {
    /// Natural size `(w, h)` (`None`: the document records none).
    pub size: Option<(f64, f64)>,
    pub registration: SymbolRegistration,
    pub export_type: SymbolExportType,
    /// 9-slice guides (`None`: 9-slice scaling off).
    pub nine_slice: Option<SymbolNineSlice>,
    /// Align to Pixel Grid.
    pub pixel_aligned: bool,
}

impl SymbolOptions {
    /// The options `d` keeps for symbol `name`.
    pub fn of(d: &Document, name: &str) -> Self {
        Self {
            size: stored_natural_size(d, name),
            registration: d.symbol_registration(name),
            export_type: d.symbol_export_type(name),
            nine_slice: d.symbol_nine_slice(name),
            pixel_aligned: d.symbol_pixel_aligned(name),
        }
    }

    /// Make them the options of `d`'s symbol `name`.
    pub fn give(&self, d: &mut Document, name: &str) {
        set_natural_size(d, name, self.size);
        d.set_symbol_registration(name, self.registration);
        d.set_symbol_export_type(name, self.export_type);
        d.set_symbol_nine_slice(name, self.nine_slice);
        d.set_symbol_pixel_aligned(name, self.pixel_aligned);
    }
}

/// Whether a name ends in the fingerprint syntax of a shortened swatch copy.
pub fn has_swatch_source_tag(name: &str) -> bool {
    name.rsplit_once('~').is_some_and(|(_, tag)| tag.len() == 64 && tag.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Old aliases reserved 21 bytes for numbering and could lose up to three more at a UTF-8 boundary.
pub fn could_be_legacy_plate_prefix(name: &str) -> bool {
    let limit = vectorcraft_doc::separated::MAX_NAME - 21;
    (limit - 3..=limit).contains(&name.len())
}

/// A numbered swatch copy, shortening only raster plate names at a UTF-8 boundary.
pub fn numbered_swatch_name(base: &str, i: usize, plate: bool) -> String {
    let number = format!(" {i}");
    let source_tag = has_swatch_source_tag(base);
    let needs_shortening = base.len().saturating_add(number.len()) > vectorcraft_doc::separated::MAX_NAME;
    let suffix = if plate && (source_tag || needs_shortening || could_be_legacy_plate_prefix(base)) {
        use sha2::Digest as _;
        let digest = vectorcraft_engine_base::to_hex(&sha2::Sha256::digest(base.as_bytes()));
        format!("~{digest}{number}")
    } else {
        number
    };
    let mut end = base.len();
    if plate {
        end = end.min(vectorcraft_doc::separated::MAX_NAME.saturating_sub(suffix.len()));
        while !base.is_char_boundary(end) {
            end -= 1;
        }
    }
    format!("{}{suffix}", &base[..end])
}

/// Whether a name is a numbered copy produced for a raster plate swatch.
pub fn numbered_swatch_copy(base: &str, name: &str) -> bool {
    name.rsplit_once(' ').is_some_and(|(_, suffix)| suffix.parse::<usize>().is_ok_and(|i| i >= 2 && numbered_swatch_name(base, i, true) == name))
}

/// `base` if `taken` doesn't claim it, else the first free "base 2", "base 3", …
pub fn unique_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|i| format!("{base} {i}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}
