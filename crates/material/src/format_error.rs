#[derive(Debug, thiserror::Error)]
pub(crate) enum FormatError {
    #[error("not a material package: {0}")]
    BadPackage(String),
    #[error("image: {0}")]
    Image(String),
    #[error("image: more pixels than are left")]
    TooManyPixels,
}
