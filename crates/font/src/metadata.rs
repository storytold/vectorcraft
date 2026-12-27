//! The names and links that a font file carries about itself.

/// The names and links a font file carries about itself.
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
        self.version.is_empty() && self.fields().all(|(_, _, value)| value.is_empty())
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

    /// Checks that a font can store the version, the text and the links.
    pub fn validate(&self) -> Result<(), String> {
        self.version_parts()?;
        if self.fields().any(|(_, _, value)| value.len() > 2048) {
            return Err("Use at most 2,048 bytes of text per font metadata field.".into());
        }
        if self.fields().any(|(_, _, value)| {
            value.chars().any(|ch| matches!(ch, '\u{fffe}' | '\u{ffff}') || (ch.is_control() && !matches!(ch, '\n' | '\t' | '\r')))
        }) {
            return Err("Remove unsupported characters from font metadata.".into());
        }
        for url in [&self.vendor_url, &self.designer_url, &self.license_url].into_iter().filter(|url| !url.is_empty()) {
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
        }
        Ok(())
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
