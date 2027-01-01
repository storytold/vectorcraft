//! What an import warning says about the picture: that it holds something the document doesn't, or
//! something else.

/// A part of the text of each warning that says the file has something the document left out or
/// changed.
const LOSSES: &[&str] = &[
    "left out",
    " was skipped",
    " were skipped",
    " was not read",
    "the file ends early",
    " filled with their average color",
    " couldn't be applied as the file sets ",
    " can only approximate may look different",
    "the picture draws nothing VectorCraft reads",
];

/// Does the import warning `note` of an EMF, WMF or PICT file say that the file has something the
/// document doesn't, so that writing the document over the file loses it?
pub fn is_loss(note: &str) -> bool {
    LOSSES.iter().any(|part| note.contains(part))
}

#[cfg(test)]
mod tests {
    use super::is_loss;

    /// A picture cut short and clips left out are losses. A color profile the document uses is not.
    #[test]
    fn warnings_tell_whether_the_picture_holds_more_than_the_document() {
        assert!(is_loss(crate::import::PICT_TRUNCATED));
        assert!(is_loss(&vectorcraft_doc::clipnest::deep_clips()));
        assert!(!is_loss("the picture's color profile is kept"));
    }
}
