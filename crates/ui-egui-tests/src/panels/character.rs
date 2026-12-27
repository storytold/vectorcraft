use serde_json::json;
use vectorcraft_doc::{Document, RubyAlign, RubyPosition, RubySpan, TextKind, TextObject};
use vectorcraft_ui_egui::{VectorcraftApp, testing::steps::panels::character::shared_leading};

pub(crate) use vectorcraft_ui_egui::{
    panels::character::*,
    testing::steps::panels::character::{intercept_text_command, text_editing},
};

mod tests;
