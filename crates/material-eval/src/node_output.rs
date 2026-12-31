use crate::DeviceValue;
use craft_texture::{Image, Kind};
use materialcraft_core::{OutputFormat, Value};
use materialcraft_nodes::atomic::{MaterialImage, MaterialInput};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum NodeOutput {
    Image(Image),
    Device(Arc<MaterialImage>),
    /// A resized external texture whose automatic filtering can only sample its base level.
    BaseLevel(Image),
    /// A bound bitmap can report its bridge precision while filters sample its original integer texture.
    BoundBitmap {
        stored: Image,
        texture: Image,
        texture_format: OutputFormat,
    },
    Value(Value),
    DeviceValue(Arc<DeviceValue>),
}

impl NodeOutput {
    pub fn as_image(&self) -> Option<&Image> {
        match self {
            Self::Image(image) | Self::BaseLevel(image) | Self::BoundBitmap { stored: image, .. } => Some(image),
            Self::Device(image) => image.host(),
            Self::Value(_) | Self::DeviceValue(_) => None,
        }
    }

    pub fn as_value(&self) -> Option<&Value> {
        match self {
            Self::Image(_) | Self::BaseLevel(_) | Self::BoundBitmap { .. } | Self::Device(_) => None,
            Self::Value(value) => Some(value),
            Self::DeviceValue(value) => value.host(),
        }
    }

    /// Identify value wires without mapping a device buffer.
    pub fn is_value(&self) -> bool {
        matches!(self, Self::Value(_) | Self::DeviceValue(_))
    }

    pub fn ready_value(&self) -> Option<&Value> {
        match self {
            Self::DeviceValue(value) => value.ready_host(),
            Self::Value(value) => Some(value),
            _ => None,
        }
    }

    pub fn image_info(&self) -> Option<([u32; 2], Kind)> {
        if let Self::Device(image) = self {
            Some((image.size, image.kind))
        } else {
            self.as_image().map(|image| ([image.width(), image.height()], image.kind()))
        }
    }

    pub fn ready_image(&self) -> Option<&Image> {
        match self {
            Self::Device(image) => image.ready_host(),
            _ => self.as_image(),
        }
    }

    pub(crate) fn material_input(&self, declared: OutputFormat) -> Option<(MaterialInput<'_>, OutputFormat)> {
        if let Self::Device(image) = self {
            Some((MaterialInput::Device(image), declared))
        } else {
            self.texture(declared).map(|(image, format)| (MaterialInput::Host(image), format))
        }
    }

    pub(crate) fn texture(&self, declared: OutputFormat) -> Option<(&Image, OutputFormat)> {
        match self {
            Self::BoundBitmap { texture, texture_format, .. } => Some((texture, *texture_format)),
            Self::Image(image) | Self::BaseLevel(image) => Some((image, declared)),
            Self::Device(image) => image.host().map(|host| (host, declared)),
            Self::Value(_) | Self::DeviceValue(_) => None,
        }
    }

    pub(crate) fn planes(&self) -> impl Iterator<Item = &Image> {
        let second = match self {
            Self::BoundBitmap { texture, .. } => Some(texture),
            _ => None,
        };
        self.ready_image().into_iter().chain(second)
    }

    pub(crate) fn value_bytes(&self) -> usize {
        match self {
            Self::Value(Value::Text(text)) => size_of::<Value>().saturating_add(text.len()),
            Self::Value(_) => size_of::<Value>(),
            _ => 0,
        }
    }
}

impl PartialEq for NodeOutput {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Image(left), Self::Image(right)) | (Self::BaseLevel(left), Self::BaseLevel(right)) => left == right,
            (Self::Value(left), Self::Value(right)) => left == right,
            (Self::DeviceValue(left), Self::DeviceValue(right)) => Arc::ptr_eq(left, right) || left.host().zip(right.host()).is_some_and(|(a, b)| a == b),
            (Self::Value(left), Self::DeviceValue(right)) | (Self::DeviceValue(right), Self::Value(left)) => right.host() == Some(left),
            (Self::Device(left), Self::Device(right)) => Arc::ptr_eq(left, right) || left.host().zip(right.host()).is_some_and(|(a, b)| a == b),
            (Self::Image(left), Self::Device(right)) | (Self::Device(right), Self::Image(left)) => right.host() == Some(left),
            (Self::BoundBitmap { stored: a, texture: b, texture_format: c }, Self::BoundBitmap { stored: x, texture: y, texture_format: z }) => {
                (a, b, c) == (x, y, z)
            }
            _ => false,
        }
    }
}
