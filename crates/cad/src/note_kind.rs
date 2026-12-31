//! What an import warning says about the drawing: that it holds something the document doesn't, or
//! something else.

/// A part of the text of each warning that says the file has something the document left out or
/// changed.
const LOSSES: &[&str] = &[
    "left out",
    " was skipped",
    " were skipped",
    "VectorCraft can't read",
    " limited to ",
    " come in as ",
    " come in with",
    " come in uncut",
    " comes in wider than ",
    " may come in along ",
    " drawn solid",
    " filled solid",
    " filled as if ",
    " drawn through",
    " take their multileader's",
    " keep their file's transparency",
    " loses that setting",
    " closed with straight lines",
    " are not grouped",
    " doesn't clip the art",
    " drawn on the last artboard",
    "plot size (PS) was ignored",
];

/// The end of the warning that names a layout without art, after "the" and the layout's name.
pub(crate) const NO_ART: &str = " layout has no art";

/// Does the import warning `note` of a DXF, DWG or HP-GL file say that the file has something the
/// document doesn't, so that writing the document over the file loses it?
pub fn is_loss(note: &str) -> bool {
    !note.ends_with(NO_ART) && LOSSES.iter().any(|part| note.contains(part))
}
