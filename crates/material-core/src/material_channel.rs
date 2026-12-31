use serde::{Deserialize, Serialize};

/// Texture channels supported by the material preview
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaterialChannel {
    BaseColor,
    Normal,
    Roughness,
    Metallic,
    Height,
    AmbientOcclusion,
    Emissive,
    Opacity,
    /// How much light scatters under the surface
    Scattering,
    /// The color of the light that scatters under the surface
    ScatteringColor,
    Specular,
    Glossiness,
    SpecularLevel,
    SpecularWeight,
    SpecularEdgeColor,
    AnisotropyLevel,
    AnisotropyAngle,
    #[serde(rename = "IOR")]
    Ior,
    ScatteringDistance,
    ScatteringDistanceScale,
    Transmissive,
    AbsorptionColor,
    AbsorptionDistance,
    CoatOpacity,
    CoatColor,
    CoatRoughness,
    CoatSpecularLevel,
    CoatNormal,
    #[serde(rename = "coatIOR")]
    CoatIor,
    SheenOpacity,
    SheenColor,
    SheenRoughness,
    CoatAnisotropy,
    SpecularColor,
    TransmissionColor,
    DiffuseRoughness,
    ThinFilm,
    ThinFilmThickness,
    #[serde(rename = "thinFilmIOR")]
    ThinFilmIor,
    BaseWeight,
    Tangent,
    CoatTangent,
    TransmissionScatter,
    TransmissionScatterAnisotropy,
    TransmissionDispersionScale,
    TransmissionDispersionAbbeNumber,
}

impl MaterialChannel {
    pub const ALL: [Self; 46] = [
        Self::BaseColor,
        Self::Normal,
        Self::Roughness,
        Self::Metallic,
        Self::Height,
        Self::AmbientOcclusion,
        Self::Emissive,
        Self::Opacity,
        Self::Scattering,
        Self::ScatteringColor,
        Self::Specular,
        Self::Glossiness,
        Self::SpecularLevel,
        Self::SpecularWeight,
        Self::SpecularEdgeColor,
        Self::AnisotropyLevel,
        Self::AnisotropyAngle,
        Self::Ior,
        Self::ScatteringDistance,
        Self::ScatteringDistanceScale,
        Self::Transmissive,
        Self::AbsorptionColor,
        Self::AbsorptionDistance,
        Self::CoatOpacity,
        Self::CoatColor,
        Self::CoatRoughness,
        Self::CoatSpecularLevel,
        Self::CoatNormal,
        Self::CoatIor,
        Self::SheenOpacity,
        Self::SheenColor,
        Self::SheenRoughness,
        Self::CoatAnisotropy,
        Self::SpecularColor,
        Self::TransmissionColor,
        Self::DiffuseRoughness,
        Self::ThinFilm,
        Self::ThinFilmThickness,
        Self::ThinFilmIor,
        Self::BaseWeight,
        Self::Tangent,
        Self::CoatTangent,
        Self::TransmissionScatter,
        Self::TransmissionScatterAnisotropy,
        Self::TransmissionDispersionScale,
        Self::TransmissionDispersionAbbeNumber,
    ];

    /// Both specular maps follow the weight switch, but only the weight map replaces its slider.
    pub const fn switch(self) -> Self {
        match self {
            Self::SpecularLevel => Self::SpecularWeight,
            channel => channel,
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::BaseColor => "baseColor",
            Self::Normal => "normal",
            Self::Roughness => "roughness",
            Self::Metallic => "metallic",
            Self::Height => "height",
            Self::AmbientOcclusion => "ambientOcclusion",
            Self::Emissive => "emissive",
            Self::Opacity => "opacity",
            Self::Scattering => "scattering",
            Self::ScatteringColor => "scatteringColor",
            Self::Specular => "specular",
            Self::Glossiness => "glossiness",
            Self::SpecularLevel => "specularLevel",
            Self::SpecularWeight => "specularWeight",
            Self::SpecularEdgeColor => "specularEdgeColor",
            Self::AnisotropyLevel => "anisotropyLevel",
            Self::AnisotropyAngle => "anisotropyAngle",
            Self::Ior => "IOR",
            Self::ScatteringDistance => "scatteringDistance",
            Self::ScatteringDistanceScale => "scatteringDistanceScale",
            Self::Transmissive => "transmissive",
            Self::AbsorptionColor => "absorptionColor",
            Self::AbsorptionDistance => "absorptionDistance",
            Self::CoatOpacity => "coatOpacity",
            Self::CoatColor => "coatColor",
            Self::CoatRoughness => "coatRoughness",
            Self::CoatSpecularLevel => "coatSpecularLevel",
            Self::CoatNormal => "coatNormal",
            Self::CoatIor => "coatIOR",
            Self::SheenOpacity => "sheenOpacity",
            Self::SheenColor => "sheenColor",
            Self::SheenRoughness => "sheenRoughness",
            Self::CoatAnisotropy => "coatAnisotropy",
            Self::SpecularColor => "specularColor",
            Self::TransmissionColor => "transmissionColor",
            Self::DiffuseRoughness => "diffuseRoughness",
            Self::ThinFilm => "thinFilm",
            Self::ThinFilmThickness => "thinFilmThickness",
            Self::ThinFilmIor => "thinFilmIOR",
            Self::BaseWeight => "baseWeight",
            Self::Tangent => "tangent",
            Self::CoatTangent => "coatTangent",
            Self::TransmissionScatter => "transmissionScatter",
            Self::TransmissionScatterAnisotropy => "transmissionScatterAnisotropy",
            Self::TransmissionDispersionScale => "transmissionDispersionScale",
            Self::TransmissionDispersionAbbeNumber => "transmissionDispersionAbbeNumber",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::BaseColor => "Base color",
            Self::Normal => "Normal",
            Self::Roughness => "Roughness",
            Self::Metallic => "Metallic",
            Self::Height => "Height",
            Self::AmbientOcclusion => "Ambient occlusion",
            Self::Emissive => "Emissive",
            Self::Opacity => "Opacity",
            Self::Scattering => "Scattering",
            Self::ScatteringColor => "Scattering color",
            Self::Specular => "Specular",
            Self::Glossiness => "Glossiness",
            Self::SpecularLevel => "Specular level",
            Self::SpecularWeight => "Specular weight",
            Self::SpecularEdgeColor => "Specular edge color",
            Self::AnisotropyLevel => "Anisotropy level",
            Self::AnisotropyAngle => "Anisotropy angle",
            Self::Ior => "Index of refraction",
            Self::ScatteringDistance => "Scattering distance",
            Self::ScatteringDistanceScale => "Scattering distance scale",
            Self::Transmissive => "Transmissive",
            Self::AbsorptionColor => "Absorption color",
            Self::AbsorptionDistance => "Absorption distance",
            Self::CoatOpacity => "Coat opacity",
            Self::CoatColor => "Coat color",
            Self::CoatRoughness => "Coat roughness",
            Self::CoatSpecularLevel => "Coat specular level",
            Self::CoatNormal => "Coat normal",
            Self::CoatIor => "Coat index of refraction",
            Self::SheenOpacity => "Sheen opacity",
            Self::SheenColor => "Sheen color",
            Self::SheenRoughness => "Sheen roughness",
            Self::CoatAnisotropy => "Coat anisotropy",
            Self::SpecularColor => "Specular color",
            Self::TransmissionColor => "Transmission color",
            Self::DiffuseRoughness => "Diffuse roughness",
            Self::ThinFilm => "Thin-film weight",
            Self::ThinFilmThickness => "Thin-film thickness",
            Self::ThinFilmIor => "Thin-film index of refraction",
            Self::BaseWeight => "Base weight",
            Self::Tangent => "Tangent",
            Self::CoatTangent => "Coat tangent",
            Self::TransmissionScatter => "Transmission scatter",
            Self::TransmissionScatterAnisotropy => "Transmission scatter anisotropy",
            Self::TransmissionDispersionScale => "Transmission dispersion scale",
            Self::TransmissionDispersionAbbeNumber => "Transmission Abbe number",
        }
    }

    /// Color images and vector data need three samples. A gray image on one of these
    /// channels supplies that same value for all three components.
    pub fn is_scalar(self) -> bool {
        !matches!(
            self,
            Self::BaseColor
                | Self::Normal
                | Self::Emissive
                | Self::ScatteringColor
                | Self::Specular
                | Self::SpecularEdgeColor
                | Self::ScatteringDistanceScale
                | Self::AbsorptionColor
                | Self::CoatColor
                | Self::CoatNormal
                | Self::SheenColor
                | Self::SpecularColor
                | Self::TransmissionColor
                | Self::Tangent
                | Self::CoatTangent
                | Self::TransmissionScatter
        )
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let id = id.trim();
        if id.eq_ignore_ascii_case("diffuse") {
            return Some(Self::BaseColor);
        }
        Self::ALL.into_iter().find(|channel| channel.id().eq_ignore_ascii_case(id))
    }

    /// Resolve an authored output role without changing its spelling or the channel ID.
    /// Only aliases that can use the same samples directly belong here.
    pub fn from_usage(usage: &str) -> Option<Self> {
        const ALIASES: &[(&str, MaterialChannel)] = &[
            ("diffuseColor", MaterialChannel::BaseColor),
            ("baseMetalness", MaterialChannel::Metallic),
            ("metalness", MaterialChannel::Metallic),
            ("baseDiffuseRoughness", MaterialChannel::DiffuseRoughness),
            ("specularRoughness", MaterialChannel::Roughness),
            ("specularRoughnessAnisotropy", MaterialChannel::AnisotropyLevel),
            ("specularAnisotropy", MaterialChannel::AnisotropyLevel),
            ("specularAnisotropyAngle", MaterialChannel::AnisotropyAngle),
            ("specularIor", MaterialChannel::Ior),
            ("transmissionWeight", MaterialChannel::Transmissive),
            ("transmissionDepth", MaterialChannel::AbsorptionDistance),
            ("subsurfaceWeight", MaterialChannel::Scattering),
            ("translucency", MaterialChannel::Scattering),
            ("subsurfaceColor", MaterialChannel::ScatteringColor),
            ("subsurfaceRadius", MaterialChannel::ScatteringDistance),
            ("subsurfaceRadiusScale", MaterialChannel::ScatteringDistanceScale),
            ("coatWeight", MaterialChannel::CoatOpacity),
            ("coatRoughnessAnisotropy", MaterialChannel::CoatAnisotropy),
            ("fuzzWeight", MaterialChannel::SheenOpacity),
            ("fuzzColor", MaterialChannel::SheenColor),
            ("fuzzRoughness", MaterialChannel::SheenRoughness),
            ("emissionColor", MaterialChannel::Emissive),
            ("thinFilmWeight", MaterialChannel::ThinFilm),
            ("geometryOpacity", MaterialChannel::Opacity),
            ("geometryNormal", MaterialChannel::Normal),
        ];
        let usage = usage.trim();
        Self::from_id(usage).or_else(|| ALIASES.iter().find_map(|&(name, channel)| usage.eq_ignore_ascii_case(name).then_some(channel)))
    }
}
