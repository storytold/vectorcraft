use crate::MaterialChannel;
use craft_material_document::ComponentUsage as DocumentUsage;

/// Input/output semantics shared by node properties, SBS and texture exports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComponentUsage {
    pub id: &'static str,
    pub label: &'static str,
}

// Keep the original slots through user7 stable when the shared catalog grows
const DOCUMENT_USAGES: &[DocumentUsage] = DocumentUsage::ALL.split_at(48).0;
const PREVIEW_USAGES: &[MaterialChannel] = &[
    MaterialChannel::CoatAnisotropy,
    MaterialChannel::SpecularColor,
    MaterialChannel::TransmissionColor,
    MaterialChannel::DiffuseRoughness,
    MaterialChannel::ThinFilm,
    MaterialChannel::ThinFilmThickness,
    MaterialChannel::ThinFilmIor,
    MaterialChannel::BaseWeight,
    MaterialChannel::Tangent,
    MaterialChannel::CoatTangent,
    MaterialChannel::TransmissionScatter,
    MaterialChannel::TransmissionScatterAnisotropy,
    MaterialChannel::TransmissionDispersionScale,
    MaterialChannel::TransmissionDispersionAbbeNumber,
    MaterialChannel::SpecularWeight,
];

impl ComponentUsage {
    pub const ANY: Self = Self { id: DocumentUsage::ANY.id, label: DocumentUsage::ANY.label };
    pub const ANY_INDEX: u32 = DocumentUsage::ANY_INDEX;

    pub const ALL: &'static [Self] = &{
        let mut usages = [Self::ANY; DOCUMENT_USAGES.len() + PREVIEW_USAGES.len()];
        let mut index = 0;
        while index < DOCUMENT_USAGES.len() {
            let usage = DOCUMENT_USAGES[index];
            usages[index] = Self { id: usage.id, label: usage.label };
            index += 1;
        }
        while index < usages.len() {
            let channel = PREVIEW_USAGES[index - DOCUMENT_USAGES.len()];
            usages[index] = Self { id: channel.id(), label: channel.label() };
            index += 1;
        }
        usages
    };

    pub const LABELS: &'static [&'static str] = &{
        let mut labels = [""; Self::ALL.len()];
        let mut index = 0;
        while index < labels.len() {
            labels[index] = Self::ALL[index].label;
            index += 1;
        }
        labels
    };

    pub fn from_index(index: u32) -> Self {
        Self::ALL.get(index as usize).copied().unwrap_or(Self::ANY)
    }

    pub fn index(id: &str) -> u32 {
        Self::ALL.iter().position(|usage| usage.id.eq_ignore_ascii_case(id.trim())).map_or(Self::ANY_INDEX, |index| index as u32)
    }
}
