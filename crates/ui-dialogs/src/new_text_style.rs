//! What the dialogs and panels of this crate use of the app's `dialogs::new_text_style`.

use super::char_style_options::{self, style_dialog};
use super::para_style_options;
use craft::ui::patterns::form_dialogs::HostedPropertiesDialog;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use vectorcraft_engine::cmd::textstyles::StyleAttrs;

/// The dialog kind of New Character Style and New Paragraph Style.
pub const KIND: &str = "newTextStyle";

/// What the dialog opened with: the character or the paragraph side's.
pub enum Opening {
    /// A character style.
    Char(Arc<char_style_options::Opening>),
    /// A paragraph style.
    Para(Arc<para_style_options::Opening>),
}

/// The open New Character Style or New Paragraph Style dialog.
pub struct NewTextStyle {
    /// The form on the dialog host.
    pub inner: HostedPropertiesDialog,
    /// What the form opened on.
    pub opening: Opening,
    /// Whether the dialog makes a paragraph style.
    pub para: bool,
    /// The opening document's uid and revert count.
    pub document: (u64, u64),
    /// The text the style is made from and the style's attributes, as the command OK runs takes them.
    pub target: Value,
}

style_dialog!(NewTextStyle, KIND);

impl NewTextStyle {
    /// The new style's attributes as the dialog's values set them, or why they are refused.
    pub fn edited(&self) -> Result<StyleAttrs, String> {
        match &self.opening {
            Opening::Char(opening) => Ok(StyleAttrs { attrs: char_style_options::edited_attrs(self.inner.fields(), opening)?, chars: Map::new() }),
            Opening::Para(opening) => para_style_options::edited_style(self.inner.fields(), opening),
        }
    }

    /// The parameters of `charStyle.new` or `paraStyle.new` for the text the dialog opened on and `style`.
    fn command(&self, style: StyleAttrs) -> Value {
        let mut params = self.target.clone();
        params["name"] = json!(self.inner.fields().text("name").unwrap_or_default());
        params["attrs"] = Value::Object(style.attrs);
        if self.para {
            params["charAttrs"] = Value::Object(style.chars);
        }
        params
    }
}
