//! The names, links and embedding restriction that a font file carries about itself.

pub use craft_font_info::authored_names::windows_language;
use craft_font_info::authored_names::{self, DefaultNameEncoding, DefaultNameRecord, NameError, NameField};
use write_fonts::tables::name::Name;

/// The most localized names in one font.
pub const MAX_LOCALIZED_NAMES: usize = 256;
/// The Windows language ID of US English, the language of the names outside of [`FontMetadata::localized_names`].
const US_ENGLISH: u16 = 0x409;
/// More UTF-16 units than the family, style and version names, the axis names and 20 instance names have together.
const RESERVED_NAME_UNITS: usize = 2048;
const UNSUPPORTED_ENCODING: &str = "A font name has an unsupported encoding.";
/// An ID after those of the axis and instance names.
const LAST_NAME_ID: u16 = 0x7fff;

/// The names, links and embedding restriction a font file carries about itself.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FontMetadata {
    pub version: String,
    pub copyright: String,
    pub trademark: String,
    pub manufacturer: String,
    pub designer: String,
    pub description: String,
    pub vendor_url: String,
    pub designer_url: String,
    pub license: String,
    pub license_url: String,
    /// Which embedding the font allows, as the `fsType` value of its `OS/2` table. 0 sets no restriction.
    #[serde(skip_serializing_if = "is_unrestricted")]
    pub fs_type: u16,
    /// Names in languages other than US English.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub localized_names: Vec<LocalizedName>,
}

/// The `fsType` values that forbid embedding, allow it for previews and printing, and allow it in editable documents, the
/// strictest first. A font has one of them at most.
const EMBEDDING_LEVELS: [u16; 3] = [0x2, 0x4, 0x8];
/// The `fsType` bits that forbid subsetting and allow embedding of bitmaps only. They stand beside a level.
const EMBEDDING_LIMITS: u16 = 0x300;

fn is_unrestricted(fs_type: &u16) -> bool {
    *fs_type == 0
}

/// The `fsType` value that a new font can store for `fs_type`, which a font file or a font source has. Reserved bits are
/// left out. Of several levels the least strict one stays, which is what older fonts mean by them
/// (<https://learn.microsoft.com/en-us/typography/opentype/spec/os2#fstype>).
pub fn stored_fs_type(fs_type: u16) -> u16 {
    let level = EMBEDDING_LEVELS.into_iter().rfind(|level| fs_type & level != 0).unwrap_or(0);
    level | (fs_type & EMBEDDING_LIMITS)
}

/// One name of the font in one language.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LocalizedName {
    /// A language tag such as `fr-FR`.
    pub language: String,
    /// Which name of the font it is.
    pub field: LocalizedField,
    /// The name in the language, stored as it is.
    pub text: String,
}

/// The names that a font can have in several languages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalizedField {
    /// The family name.
    #[default]
    Family,
    /// The name of the style in the family, which OpenType calls the subfamily.
    Style,
    /// The family and style in one name. It does not follow [`Self::Family`] and [`Self::Style`].
    FullName,
    /// The copyright notice.
    Copyright,
    /// The trademark notice.
    Trademark,
    /// The name of the manufacturer.
    Manufacturer,
    /// The name of the designer.
    Designer,
    /// The description of the font.
    Description,
    /// The website of the manufacturer.
    VendorUrl,
    /// The website of the designer.
    DesignerUrl,
    /// The text of the license.
    License,
    /// The website with the license.
    LicenseUrl,
}

impl LocalizedField {
    /// Every field, in the order that Create Font lists them.
    pub const ALL: [Self; 12] = [
        Self::Family,
        Self::Style,
        Self::FullName,
        Self::Copyright,
        Self::Trademark,
        Self::Manufacturer,
        Self::Designer,
        Self::Description,
        Self::VendorUrl,
        Self::DesignerUrl,
        Self::License,
        Self::LicenseUrl,
    ];

    fn name_field(self) -> NameField {
        match self {
            Self::Family => NameField::Family,
            Self::Style => NameField::Subfamily,
            Self::FullName => NameField::FullName,
            Self::Copyright => NameField::Copyright,
            Self::Trademark => NameField::Trademark,
            Self::Manufacturer => NameField::Manufacturer,
            Self::Designer => NameField::Designer,
            Self::Description => NameField::Description,
            Self::VendorUrl => NameField::VendorUrl,
            Self::DesignerUrl => NameField::DesignerUrl,
            Self::License => NameField::License,
            Self::LicenseUrl => NameField::LicenseUrl,
        }
    }

    /// The OpenType name ID of the field.
    pub fn name_id(self) -> u16 {
        self.name_field() as u16
    }

    /// The field with this OpenType name ID.
    pub fn from_name_id(id: u16) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.name_id() == id)
    }

    fn is_url(self) -> bool {
        matches!(self, Self::VendorUrl | Self::DesignerUrl | Self::LicenseUrl)
    }

    /// Whether the text of the field can have several lines.
    pub fn has_lines(self) -> bool {
        matches!(self, Self::Copyright | Self::Trademark | Self::Description | Self::License)
    }
}

impl LocalizedName {
    /// Checks whether this name has a valid language and text.
    pub fn is_valid(&self) -> bool {
        self.check().is_ok()
    }

    /// Checks the language and the text, and returns the usual spelling of the language tag.
    fn check(&self) -> Result<String, String> {
        let language = authored_names::canonical_language(&self.language).map_err(name_error)?;
        if language == "en-US" {
            return Err("Use another language. The other font settings hold the US English names.".into());
        }
        if self.text.trim().is_empty() {
            return Err("Enter the text of each localized name.".into());
        }
        check_text(&self.text)?;
        if !self.field.has_lines() && self.text.chars().any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')) {
            return Err("Use one line of text without tabs for this localized name.".into());
        }
        if self.field.is_url() {
            check_url(&self.text)?;
        }
        Ok(language)
    }

    fn record(&self) -> authored_names::LocalizedName {
        authored_names::LocalizedName { language: self.language.clone(), field: self.field.name_field(), text: self.text.clone() }
    }

    /// The numeric ID that the Windows platform has for the language, or `None` when a font can only store its tag.
    pub(crate) fn windows_language_id(&self) -> Option<u16> {
        authored_names::windows_language_id(&self.language)
    }
}

fn name_error(error: NameError) -> String {
    match error {
        NameError::InvalidLanguage(tag) => format!("Use a language tag such as fr-FR for each localized name.\n{tag}"),
        NameError::DuplicateName => "Set each name only once for a language.".into(),
        NameError::TableTooLarge => "Use fewer or shorter localized names in this font.".into(),
        error => error.to_string(),
    }
}

/// Whether `value` has characters that need the full Unicode encoding.
pub(crate) fn is_supplementary(value: &str) -> bool {
    value.chars().any(|ch| ch > '\u{ffff}')
}

fn check_text(value: &str) -> Result<(), String> {
    if value.len() > 2048 {
        return Err("Use at most 2,048 bytes of text per font metadata field.".into());
    }
    if value.chars().any(|ch| matches!(ch, '\u{fffe}' | '\u{ffff}') || (ch.is_control() && !matches!(ch, '\n' | '\t' | '\r'))) {
        return Err("Remove unsupported characters from font metadata.".into());
    }
    Ok(())
}

fn check_url(url: &str) -> Result<(), String> {
    if url.split_once("://").and_then(|(_, rest)| rest.split(['/', '?', '#']).next()).is_some_and(|authority| authority.contains('@')) {
        return Err("Remove credentials from font metadata URLs.".into());
    }
    let violation = std::cell::Cell::new(false);
    let report_violation = |_| violation.set(true);
    let valid = !url.contains('\\')
        && !url.chars().any(char::is_whitespace)
        && url.split_once("://").is_some_and(|(scheme, address)| {
            (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) && !address.starts_with('/')
        })
        && url::Url::options().syntax_violation_callback(Some(&report_violation)).parse(url).is_ok_and(|parsed| {
            matches!(parsed.scheme(), "http" | "https") && parsed.has_host() && parsed.username().is_empty() && parsed.password().is_none()
        });
    if !valid {
        return Err("Use absolute HTTP or HTTPS URLs in font metadata.".into());
    }
    if violation.get() {
        return Err("Percent-encode unsupported URL characters and use valid percent escapes in font metadata.".into());
    }
    Ok(())
}

impl FontMetadata {
    pub(crate) fn deserialize_object<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::{Deserialize as _, de::Error as _};
        let value = serde_json::Value::deserialize(deserializer)?;
        if !value.is_object() {
            return Err(D::Error::custom("Specify a font metadata object."));
        }
        serde_json::from_value(value).map_err(D::Error::custom)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.version.is_empty() && self.fs_type == 0 && self.localized_names.is_empty() && self.fields().all(|(_, _, value)| value.is_empty())
    }

    pub(crate) fn version_parts(&self) -> Result<(u16, u16), String> {
        if self.version.is_empty() {
            return Ok((1, 0));
        }
        let invalid = "Use a font version such as 1.025 with up to three decimal digits.";
        let (major, minor) = self.version.split_once('.').ok_or(invalid)?;
        let valid_digits = |s: &str| !s.is_empty() && s.bytes().all(|byte| byte.is_ascii_digit());
        if !valid_digits(major) || !valid_digits(minor) || minor.len() > 3 || major.len() > 5 {
            return Err(invalid.into());
        }
        let major = major.parse::<u16>().ok().filter(|major| *major <= 32767).ok_or(invalid)?;
        let fraction = minor.parse::<u16>().map_err(|_| invalid)? * 10_u16.pow((3 - minor.len()) as u32);
        Ok((major, fraction))
    }

    /// Checks that a font can store the version, the embedding restriction, the text, the links and the localized names.
    pub fn validate(&self) -> Result<(), String> {
        self.version_parts()?;
        if stored_fs_type(self.fs_type) != self.fs_type {
            return Err("Use 0, 2, 4 or 8 for fsType, plus 256 to forbid subsetting and 512 to allow bitmap embedding only.".into());
        }
        for (_, _, value) in self.fields() {
            check_text(value)?;
        }
        for url in [&self.vendor_url, &self.designer_url, &self.license_url].into_iter().filter(|url| !url.is_empty()) {
            check_url(url)?;
        }
        self.check_localized_names(&self.localized_names)
    }

    /// Checks each of `names`, that no language has a field twice, and that a font can hold them beside its other names.
    fn check_localized_names(&self, names: &[LocalizedName]) -> Result<(), String> {
        if names.is_empty() {
            return Ok(());
        }
        if names.len() > MAX_LOCALIZED_NAMES {
            return Err("Use at most 256 localized names in a font.".into());
        }
        for name in names {
            name.check()?;
        }
        // The names of the font, its axes and its instances are not known here, so a text as long as all of them takes
        // their place. The name after it has the last ID, because the text counts only for the names that follow it.
        let mut defaults = vec![
            DefaultNameRecord { encoding: DefaultNameEncoding::WindowsBmp, name_id: 6, text: "A".repeat(RESERVED_NAME_UNITS) },
            DefaultNameRecord { encoding: DefaultNameEncoding::WindowsBmp, name_id: LAST_NAME_ID, text: "A".into() },
        ];
        for (name_id, _, value) in self.fields().filter(|(_, _, value)| !value.is_empty()) {
            let mut add = |encoding| defaults.push(DefaultNameRecord { encoding, name_id, text: value.to_owned() });
            if is_supplementary(value) {
                add(DefaultNameEncoding::UnicodeFull);
                add(DefaultNameEncoding::WindowsFull);
            } else {
                add(DefaultNameEncoding::WindowsBmp);
            }
        }
        let localized: Vec<_> = names.iter().map(LocalizedName::record).collect();
        authored_names::write_name_records(&defaults, &localized).map(drop).map_err(name_error)
    }

    /// Adds a localized name, or replaces the text of the same field in the same language. → whether the names changed.
    pub fn set_localized_name(&mut self, mut name: LocalizedName) -> Result<bool, String> {
        name.language = name.check()?;
        let mut names = self.localized_names.clone();
        // A font cannot tell two tags of one Windows language ID apart.
        let id = name.windows_language_id();
        let same = |other: &LocalizedName| {
            other.field == name.field
                && ((id.is_some() && other.windows_language_id() == id)
                    || authored_names::canonical_language(&other.language).is_ok_and(|language| language == name.language))
        };
        match names.iter_mut().find(|other| same(other)) {
            Some(other) => *other = name,
            None => names.push(name),
        }
        names.sort_by(|a, b| (&a.language, a.field).cmp(&(&b.language, b.field)));
        if names == self.localized_names {
            return Ok(false);
        }
        self.check_localized_names(&names)?;
        self.localized_names = names;
        Ok(true)
    }

    /// Whether a name needs the full Unicode encoding.
    pub(crate) fn is_supplementary(&self) -> bool {
        self.fields().any(|(_, _, value)| is_supplementary(value)) || self.localized_names.iter().any(|name| is_supplementary(&name.text))
    }

    /// The font's name table: the US English names in `name` and the localized names.
    pub(crate) fn name_table(&self, name: &Name) -> Result<Vec<u8>, String> {
        if self.localized_names.is_empty() {
            return write_fonts::dump_table(name).map_err(|error| error.to_string());
        }
        let defaults = name
            .name_record
            .iter()
            .map(|record| {
                let encoding = match (record.platform_id, record.encoding_id, record.language_id) {
                    (3, 1, US_ENGLISH) => DefaultNameEncoding::WindowsBmp,
                    (3, 10, US_ENGLISH) => DefaultNameEncoding::WindowsFull,
                    (0, 4, 0) => DefaultNameEncoding::UnicodeFull,
                    _ => return Err(UNSUPPORTED_ENCODING.to_owned()),
                };
                Ok(DefaultNameRecord { encoding, name_id: record.name_id.to_u16(), text: (*record.string).clone() })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let localized: Vec<_> = self.localized_names.iter().map(LocalizedName::record).collect();
        authored_names::write_name_records(&defaults, &localized).map_err(name_error)
    }

    pub(crate) fn fields(&self) -> impl Iterator<Item = (u16, &'static str, &str)> {
        [
            (0, "copyright", self.copyright.as_str()),
            (7, "trademark", &self.trademark),
            (8, "openTypeNameManufacturer", &self.manufacturer),
            (9, "openTypeNameDesigner", &self.designer),
            (10, "openTypeNameDescription", &self.description),
            (11, "openTypeNameManufacturerURL", &self.vendor_url),
            (12, "openTypeNameDesignerURL", &self.designer_url),
            (13, "openTypeNameLicense", &self.license),
            (14, "openTypeNameLicenseURL", &self.license_url),
        ]
        .into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn localized(language: &str, field: LocalizedField, text: &str) -> LocalizedName {
        LocalizedName { language: language.into(), field, text: text.into() }
    }

    #[test]
    fn an_embedding_restriction_has_one_level_and_known_bits() {
        let checked = |fs_type| FontMetadata { fs_type, ..Default::default() }.validate();
        for fs_type in [0, 0x2, 0x4, 0x8, 0x100, 0x304] {
            assert_eq!(checked(fs_type), Ok(()), "{fs_type:#x}");
        }
        for fs_type in [0x1, 0x6, 0xc, 0x10, 0x8002] {
            assert!(checked(fs_type).is_err_and(|error| error.contains("fsType")), "{fs_type:#x}");
        }
    }

    #[test]
    fn an_embedding_restriction_is_saved_only_when_the_font_has_one() -> Result<(), String> {
        let saved = |fs_type| serde_json::to_value(FontMetadata { fs_type, ..Default::default() }).map_err(|error| error.to_string());
        assert_eq!(saved(0x4)?["fsType"], 4);
        assert_eq!(saved(0)?.get("fsType"), None);
        assert!(!FontMetadata { fs_type: 0x4, ..Default::default() }.is_empty(), "the font settings keep the restriction");
        Ok(())
    }

    #[test]
    fn setting_a_localized_name_replaces_the_same_field_of_the_language() -> Result<(), String> {
        let mut metadata = FontMetadata { localized_names: vec![localized("FR-fr", LocalizedField::Family, "Vieux")], ..Default::default() };
        assert!(metadata.set_localized_name(localized("fr-fr", LocalizedField::Family, "Affiche"))?);
        assert!(metadata.set_localized_name(localized("de-DE", LocalizedField::Style, "Fett"))?);
        assert!(!metadata.set_localized_name(localized("de-de", LocalizedField::Style, "Fett"))?, "the same name is no change");
        assert_eq!(
            metadata.localized_names,
            [localized("de-DE", LocalizedField::Style, "Fett"), localized("fr-FR", LocalizedField::Family, "Affiche")]
        );
        Ok(())
    }

    #[test]
    fn setting_a_localized_name_replaces_it_under_another_tag_of_the_same_windows_language() -> Result<(), String> {
        let mut metadata = FontMetadata::default();
        for (language, field, text) in [
            ("ff-NG", LocalizedField::Family, "A"),
            ("ff-NG", LocalizedField::Style, "B"),
            ("ff-Latn-NG", LocalizedField::Family, "C"),
            // These two have no Windows ID, so they are two languages.
            ("eo", LocalizedField::Family, "D"),
            ("tlh", LocalizedField::Family, "E"),
        ] {
            assert!(metadata.set_localized_name(localized(language, field, text))?, "{language} {text}");
        }
        assert_eq!(
            metadata.localized_names,
            [
                localized("eo", LocalizedField::Family, "D"),
                localized("ff-Latn-NG", LocalizedField::Family, "C"),
                localized("ff-NG", LocalizedField::Style, "B"),
                localized("tlh", LocalizedField::Family, "E"),
            ]
        );
        Ok(())
    }

    #[test]
    fn names_that_a_font_cannot_store_are_refused() {
        let family = LocalizedField::Family;
        for (name, error) in [
            (localized("not a language", family, "A"), "Use a language tag"),
            (localized("", family, "A"), "Use a language tag"),
            (localized("en-us", family, "A"), "Use another language"),
            (localized("fr-FR", family, " "), "Enter the text"),
            (localized("fr-FR", family, "A\nB"), "Use one line"),
            (localized("fr-FR", family, "A\u{2028}B"), "Use one line"),
            (localized("fr-FR", LocalizedField::License, "A\u{1}"), "Remove unsupported characters"),
            (localized("fr-FR", LocalizedField::License, &"é".repeat(1025)), "Use at most 2,048 bytes"),
            (localized("fr-FR", LocalizedField::LicenseUrl, "example.com"), "Use absolute HTTP or HTTPS URLs"),
        ] {
            let mut metadata = FontMetadata::default();
            let refused = metadata.set_localized_name(name.clone());
            assert!(refused.as_ref().is_err_and(|message| message.starts_with(error)), "{name:?}: {refused:?}");
            assert_eq!(metadata, FontMetadata::default());
            metadata.localized_names.push(name);
            assert_eq!(metadata.validate(), refused.map(drop));
        }
        // Two tags of one Windows language ID, which a font cannot tell apart.
        let names = vec![localized("ff-NG", family, "A"), localized("ff-Latn-NG", family, "B")];
        assert_eq!(FontMetadata { localized_names: names, ..Default::default() }.validate(), Err(name_error(NameError::DuplicateName)));
    }

    /// The offsets of a name table end at 65,535 bytes.
    #[test]
    fn the_other_names_of_the_font_count_toward_the_size_of_the_table() -> Result<(), String> {
        let languages =
            ["fr-FR", "es-ES", "it-IT", "ja-JP", "ko-KR", "nl-NL", "pl-PL", "pt-BR", "ru-RU", "sv-SE", "tr-TR", "uk-UA", "vi-VN", "zh-CN"];
        let mut metadata = FontMetadata::default();
        for language in languages {
            assert!(metadata.set_localized_name(localized(language, LocalizedField::License, &"A".repeat(2048)))?);
        }
        assert_eq!(metadata.validate(), Ok(()));
        metadata.copyright = "A".repeat(2048);
        metadata.description = "A".repeat(2048);
        metadata.license = "A".repeat(2048);
        assert_eq!(metadata.validate(), Err(name_error(NameError::TableTooLarge)));
        Ok(())
    }

    #[test]
    fn a_font_has_at_most_256_localized_names() -> Result<(), String> {
        let mut names = Vec::new();
        for language in 'a'..='z' {
            names.extend(LocalizedField::ALL.map(|field| {
                let text = if field.is_url() { "https://example.com" } else { "A" };
                localized(&format!("q{language}"), field, text)
            }));
        }
        let next = names[MAX_LOCALIZED_NAMES].clone();
        names.truncate(MAX_LOCALIZED_NAMES);
        let mut metadata = FontMetadata { localized_names: names, ..Default::default() };
        assert_eq!(metadata.validate(), Ok(()));
        let full = metadata.clone();
        assert!(metadata.set_localized_name(next).is_err_and(|error| error.starts_with("Use at most 256")));
        assert_eq!(metadata, full, "a refused name changes nothing");
        assert!(metadata.set_localized_name(localized("qa", LocalizedField::Family, "B"))?, "a name of a full list can change");
        Ok(())
    }

    #[test]
    fn the_name_table_keeps_the_names_that_the_font_has() -> Result<(), String> {
        use write_fonts::{tables::name::NameRecord, types::NameId};
        let record =
            |platform, encoding, language, id, text: &str| NameRecord::new(platform, encoding, language, NameId::new(id), text.to_owned().into());
        let metadata = FontMetadata { localized_names: vec![localized("fr-FR", LocalizedField::Designer, "É")], ..Default::default() };
        let name = Name::new(vec![record(3, 1, US_ENGLISH, 256, "Weight"), record(0, 4, 0, 9, "𠮷"), record(3, 10, US_ENGLISH, 9, "𠮷")]);
        let table = metadata.name_table(&name)?;
        let written = ttf_parser::name::Table::parse(&table).ok_or("Unreadable name table")?.names;
        let written: Vec<_> = written.into_iter().map(|name| (name.encoding_id, name.language_id, name.name_id, name.name.to_vec())).collect();
        let expected = [(4, 0, 9, "𠮷"), (1, US_ENGLISH, 256, "Weight"), (1, 0x40c, 9, "É"), (10, US_ENGLISH, 9, "𠮷")];
        assert_eq!(
            written,
            expected.map(|(encoding, language, id, text)| (
                encoding,
                language,
                id,
                text.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<_>>()
            ))
        );

        let macintosh = Name::new(vec![record(1, 0, 0, 1, "Proof")]);
        assert_eq!(metadata.name_table(&macintosh), Err(UNSUPPORTED_ENCODING.to_owned()));
        Ok(())
    }

    #[test]
    fn only_languages_that_windows_numbers_have_an_id() {
        assert_eq!(localized("fr-FR", LocalizedField::Copyright, "A").windows_language_id(), Some(0x40c));
        assert_eq!(localized("ja-JP", LocalizedField::Family, "A𠮷").windows_language_id(), Some(0x411));
        assert_eq!(localized("eo", LocalizedField::Family, "A").windows_language_id(), None);
    }

    #[test]
    fn every_field_has_its_own_name_id() {
        for field in LocalizedField::ALL {
            assert_eq!(LocalizedField::from_name_id(field.name_id()), Some(field));
        }
        assert_eq!(LocalizedField::from_name_id(ttf_parser::name_id::VERSION), None);
    }
}
