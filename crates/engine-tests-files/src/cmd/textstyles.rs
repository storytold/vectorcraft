use serde_json::{Value, json};
use vectorcraft_doc::{
    CharStyle, Node, NodeId, NodeKind, ParaStyle,
    text::{NORMAL_CHAR, NORMAL_PARA},
};
use vectorcraft_engine::Session;

pub(crate) use vectorcraft_engine::cmd::textstyles::*;

mod tests;
