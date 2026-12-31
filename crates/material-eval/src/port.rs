use materialcraft_core::ValueType;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Port {
    pub id: String,
    /// Whether the port carries an image instead of a value.
    pub image: bool,
    /// Concrete type of a declared value port.
    pub value_type: Option<ValueType>,
}

impl Port {
    pub fn image(id: String) -> Self {
        Self { id, image: true, value_type: None }
    }
}
