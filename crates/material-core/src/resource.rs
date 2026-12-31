use crate::{Attributes, ResourceBytes};
use craft_material_document::Resource as DocumentResource;
use serde::{Deserialize, Serialize};
use std::ops::{Deref, DerefMut};

/// A package resource with MaterialCraft library visibility and descriptive attributes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resource {
    #[serde(flatten)]
    resource: DocumentResource,
    #[serde(default = "resource_attributes")]
    pub attributes: Attributes,
}

impl Resource {
    pub fn new(name: impl Into<String>, file: impl Into<String>, bytes: ResourceBytes) -> Self {
        Self { resource: DocumentResource::new(name, file, bytes), attributes: resource_attributes() }
    }

    pub fn is_mesh(&self) -> bool {
        self.resource.is_mesh()
    }
}

impl Deref for Resource {
    type Target = DocumentResource;

    fn deref(&self) -> &Self::Target {
        &self.resource
    }
}

impl DerefMut for Resource {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.resource
    }
}

// A package's private textures stay out of library results unless explicitly included
fn resource_attributes() -> Attributes {
    Attributes { hide_in_library: true, ..Default::default() }
}
