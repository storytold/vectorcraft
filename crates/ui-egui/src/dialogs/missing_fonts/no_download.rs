//! The web build has no font store: the Missing Fonts dialog offers no download there.

use egui::Ui;
use serde_json::Value;

use super::State;
use crate::VectorcraftApp;

#[derive(Clone, Default)]
pub(super) struct Part;

#[derive(Clone, Copy)]
pub(super) enum Ask {}

/// The rows of the missing fonts show nothing about downloads.
pub(super) struct Rows;

/// No font has a Download button.
pub(super) enum Wanted {}

impl Part {
    /// What [`row`] shows.
    pub(super) fn rows(&self) -> Rows {
        Rows
    }

    /// Asks for nothing.
    pub(super) fn want(&mut self, _: &Ui, _: Option<Wanted>) -> Option<Ask> {
        None
    }

    pub(super) fn running(&self) -> bool {
        false
    }

    pub(super) fn asked(&self) -> Option<Ask> {
        None
    }

    pub(super) fn check_confirm(&mut self, _: &VectorcraftApp) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn json(&self, _: &mut Value) {}

    pub(super) fn set(&mut self, _: &str, _: &Value) -> Option<Result<(), String>> {
        None
    }
}

pub(super) fn consent(_: &mut Ui, _: &Part) -> Option<Ask> {
    None
}

pub(super) fn row(_: &mut Ui, _: &Rows, _: &Value) -> Option<Wanted> {
    None
}

pub(super) fn foot(_: &mut Ui, _: &mut Part) -> Option<Ask> {
    None
}

pub(super) fn settle(_: &mut VectorcraftApp, _: &mut State, ask: Ask) -> Result<bool, String> {
    match ask {}
}

/// Lists `fonts` in the dialog.
pub(super) fn set_fonts(state: &mut State, fonts: Vec<Value>) {
    state.fonts = fonts;
}

/// No download ends here.
pub(super) fn ended(_: &VectorcraftApp) -> Option<bool> {
    None
}

pub(super) fn finish(_: &mut VectorcraftApp) {}

pub(super) fn follow(_: &mut VectorcraftApp) {}
