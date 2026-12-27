//! What the dialogs and panels of this crate use of the app's `dialogs::export_host`.

use super::{svg_options, text_export};
use craft::ui::dialog::DialogId;

/// Which export dialog a record is.
#[derive(Clone, Debug, PartialEq)]
pub enum Export {
    /// Export As.
    As {
        /// The drawing and content generation whose export the dialog configures, when one was open.
        document: Option<(u64, u64)>,
    },
    /// The options of the raster format `format`.
    Raster {
        /// The format's id.
        format: &'static str,
    },
    /// SVG Options, for Export As, Save As or Save a Copy.
    Svg {
        /// What OK does.
        mode: svg_options::Mode,
        /// The name Save counted up from, when this dialog continues a suggested web save.
        suggested_from: Option<String>,
    },
    /// EPS Options.
    Eps,
    /// Custom Transparency Flattener Options, over EPS Options.
    EpsCustom {
        /// The EPS Options dialog it edits.
        parent: DialogId,
    },
    /// DXF Options.
    Dxf,
    /// HP-GL Options, for the document `doc`.
    Hpgl {
        /// The uid of the document the pens are read from.
        doc: u64,
    },
    /// Save for Office Documents.
    Office,
    /// Text Export Options.
    Text {
        /// The selection a Selection Only export started with.
        source: Option<text_export::SelectionSource>,
    },
    /// The options a save or open asks for before it goes on, for `action`.
    Save {
        /// The action the options belong to.
        action: String,
    },
}
