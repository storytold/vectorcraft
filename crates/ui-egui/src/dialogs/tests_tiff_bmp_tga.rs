//! BMP options and the Targa depth's rule for transparency, drawn headlessly. TIFF and Targa's
//! rows reaching the file are rows of `raster_option_rows_reach_the_export_params`.

use craft::ui::patterns::form_dialogs::DialogFields;

use super::*;

/// Targa at 24 bits, and grayscale at 8, is flattened on white; 16 and 32 bits keep transparency.
#[test]
fn targa_keeps_transparency_at_16_and_32_bits() {
    assert!(!tiff_bmp_tga::keeps_alpha("tga", &DialogFields::from_pairs([("depth", "24")])));
    assert!(tiff_bmp_tga::keeps_alpha("tga", &DialogFields::from_pairs([("depth", "32")])));
    assert!(!tiff_bmp_tga::keeps_alpha("tga", &DialogFields::from_pairs([("colorModel", "gray"), ("depth", "8")])));
    assert!(tiff_bmp_tga::keeps_alpha("tga", &DialogFields::from_pairs([("colorModel", "gray"), ("depth", "16")])));
}
