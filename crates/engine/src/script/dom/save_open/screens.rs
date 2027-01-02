//! `Document.exportForScreens(exportFolder, exportFormat, options?, itemToExport?, fileNamePrefix?)`
//! with `ExportForScreensItemToExport`, the option classes `ExportForScreensOptionsJPEG`,
//! `ExportForScreensOptionsPNG24`, `ExportForScreensOptionsPNG8`,
//! `ExportForScreensOptionsWebOptimizedSVG` and `ExportForScreensPDFOptions`, and the enumerations
//! they use, as the scripting reference pages
//! <https://www.indesignjs.de/indesignapi/illustrator/Document.html>,
//! <https://www.indesignjs.de/indesignapi/illustrator/ExportForScreensItemToExport.html>,
//! <https://www.indesignjs.de/indesignapi/illustrator/ExportForScreensOptionsJPEG.html>,
//! <https://www.indesignjs.de/indesignapi/illustrator/ExportForScreensOptionsPNG24.html>,
//! <https://www.indesignjs.de/indesignapi/illustrator/ExportForScreensOptionsPNG8.html>,
//! <https://www.indesignjs.de/indesignapi/illustrator/ExportForScreensOptionsWebOptimizedSVG.html>,
//! <https://www.indesignjs.de/indesignapi/illustrator/ExportForScreensPDFOptions.html> and
//! <https://www.indesignjs.de/indesignapi/illustrator/ExportForScreensType.html> describe.
//!
//! The method runs `document.exportForScreens` with one format row into the folder, which goes
//! through the script's file grants as a `File` opened for writing there would, and the command
//! writes only where the script's `File` objects may ([`super::exactly`]).
//! With PNG8 transparency enabled, `matte: false` preserves transparency without a white background. SVG raster images are
//! embedded; `RasterImageLocation.LINK` returns an error.
//!
//! VectorCraft's own rules, which the reference pages do not state:
//! - `exportFolder` is a `Folder`, or a `File` read as the folder at its path. The files go into
//!   that folder, without sub-folders, each named `<fileNamePrefix><name><suffix>.<extension>` as
//!   `document.exportForScreens` names them (`@2x` after a raster file of twice the size), with
//!   the characters a file name may not hold in the prefix written as `-`. The export keeps its
//!   settings in the document, as an export from the dialog does.
//! - `itemToExport` exports, in this order, the artboards of `artboards` (`all`, the default, or a
//!   range of artboard numbers such as `1-3, 5`; `""` for none), the assets of `assets` (their ids)
//!   and, with `document` true, the bounds of the whole document's art (a PDF of every artboard).
//!   One that names nothing throws. Each of the three is its own export: when a later one throws,
//!   the files of the earlier ones stay written.
//! - `ExportForScreensType.SE_JPEG100`, `SE_JPEG80`, `SE_JPEG50` and `SE_JPEG20` write JPEG at a
//!   quality of 100, 80, 50 and 20. A scale factor is from 0.01 to 64 and a resolution from 0.72
//!   to 4608 ppi.
//! - `RasterImageLocation.PRESERVE`, the default, embeds raster images as `EMBED` does, and
//!   `SVGFontType.SVGFONT`, the default, writes text as SVG text elements.
//! - Options are read as `Document.exportFile` reads them: a listed option that is not mapped is
//!   accepted at its default and throws at any other value, and a property the pages do not list
//!   throws an error that names it, unless it is `undefined`. The options object's class must be
//!   the one of `exportFormat`, and an omitted options object takes the defaults a new one holds.
//!   `null` in place of the options, `itemToExport` or `fileNamePrefix` throws a TypeError.

use serde_json::{Map, Value, json};
use vectorcraft_js::{Data, HostError};
pub(in crate::script::dom) use vectorcraft_script::dom::save_options::screens::{ENUMS, classes};
use vectorcraft_script::dom::save_options::screens::{PDF, PNG24, SVG, background, exports, folder_path, format, params, size};

use super::{
    Answer, Described, Host, Link, MAX_TEXT_BYTES, arg, builtin_preset_name, exactly, given, method, named, on_doc, plain, refused, returns,
    this_doc, warned,
};

/// `document.exportForScreens(exportFolder, exportFormat, options?, itemToExport?,
/// fileNamePrefix?)`: `document.exportForScreens` of one format row into the folder, once for each
/// of the artboards, the assets and the whole document that `itemToExport` names.
fn doc_export_for_screens(h: &Host, a: &[Data]) -> Answer {
    let doc = this_doc(h, a)?;
    let folder = folder_path(arg(a, 1))?;
    let (mut row, class) = format(arg(a, 2))?;
    let options = given(arg(a, 3));
    if matches!(options, Some(Data::Null)) {
        return Err(HostError::Type("the options must be an object".into()));
    }
    let mut q = params(class, options)?;
    if class.name == PNG24.name {
        background(&mut q);
    }
    if class.name == PDF.name {
        builtin_preset_name(h, &mut q);
    } else if class.name != SVG.name {
        size(&mut q)?;
    }
    row.extend(q);
    let exports = exports(given(arg(a, 4)))?;
    let prefix = match given(arg(a, 5)) {
        None => None,
        Some(Data::String(s)) if s.len() > MAX_TEXT_BYTES => return Err(HostError::Range("fileNamePrefix is too long".into())),
        Some(Data::String(s)) => Some(s.clone()),
        Some(_) => return Err(HostError::Type("fileNamePrefix must be a string".into())),
    };
    let real = h.disk.borrow().folder_target(folder).map_err(|m| refused(m, folder))?;
    let mut base = Map::new();
    base.insert("folder".into(), json!(plain(real)?));
    base.insert("folders".into(), json!("none"));
    base.insert("formats".into(), json!([Value::Object(row)]));
    if let Some(prefix) = prefix {
        base.insert("prefix".into(), json!(prefix));
    }
    // The artboards, the assets and the document are exported one after another into the folder:
    // a later export numbers a file whose name an earlier one took instead of writing over it.
    crate::cmd::fileio::sharing_screen_names(|| {
        for items in exports {
            let mut p = base.clone();
            p.extend(items);
            exactly(h, || on_doc(h, doc.uid, false, |h| warned(h, "Document.exportForScreens", "document.exportForScreens", &Value::Object(p))))?;
        }
        Ok(Data::Undefined)
    })
}

/// The members these add to `Document`.
pub(super) fn document_members(l: &Link) -> Vec<Described> {
    named(vec![(
        "exportForScreens",
        method(l, doc_export_for_screens),
        returns(
            "undefined",
            &[
                ("exportFolder", "Folder"),
                ("targetType", "ExportForScreensType"),
                ("options", "*"),
                ("itemToExport", "ExportForScreensItemToExport"),
                ("fileNamePrefix", "string"),
            ],
        ),
    )])
}
