//! What the dialogs and panels have the app do that takes a callback, or that needs more than one of the app's own steps.

use std::sync::Arc;

use craft::host::{PickRequest, Picked};
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::Value;
use vectorcraft_effects::MapSurface;

use crate::VectorcraftApp;
use crate::action_insert_menu_item::{Row, RowsKey};
use crate::color_context::OwnerProfiles;
use crate::file_asks::Owner;
use crate::preset_manager::{Detail, ManagerEvent};

/// Runs with the path a file was written to, and gives the reply of the command that asked for it.
pub type ThenPath = Box<dyn FnOnce(&mut VectorcraftApp, String) -> Result<Value, String>>;

/// Runs with the files the user picked, and gives the reply of the command that asked for them.
pub type ThenPicked = Box<dyn FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String>>;

/// The callbacks and combined steps the app offers the dialogs and panels.
pub trait HostHooks {
    /// Asks for files with `request`, and runs `then` with what was picked. The answer is the reply of the command that asks.
    fn ask_files(&mut self, request: PickRequest, owner: Owner, then: ThenPicked) -> Value;

    /// Runs `f` on the open 3D dialog, if one is open.
    fn with_three_d_fields(&mut self, f: &mut dyn FnMut(&mut HostedParamDialog));

    /// The numbered surfaces that Map Art of the open 3D dialog shows.
    fn shown_three_d_surfaces(&self) -> Option<Arc<Vec<MapSurface>>>;

    /// The character range and other frames affected by a Type tool paste, as `clipboard.conflicts` takes them.
    fn type_paste_conflict_target(&self, command: &str, params: &Value) -> Option<Value>;

    /// Runs command `id`, which returns a file's bytes, saves them to a file that the user picks with `name` suggested, and
    /// runs `then` with its path.
    fn save_command_output_named_then(&mut self, id: &str, name: &str, params: Value, then: ThenPath) -> Result<Value, String>;

    /// The rows of Insert Menu Item: the menu items that can be a step of an action.
    fn insertable_rows(&self) -> Vec<Row>;

    /// What [`insertable_rows`](HostHooks::insertable_rows) would be built from now.
    fn insertable_rows_key(&self) -> RowsKey;

    /// Binds the open color dialog `id` to the drawing `owner`: its rows show colors through `profiles`.
    fn bind_color_dialog(&mut self, id: DialogId, owner: u64, profiles: OwnerProfiles);

    /// What the presets manager shows beside the list for the print preset `name`: how it differs from [Default].
    fn print_preset_detail(&self, name: &str) -> Vec<Detail>;

    /// Carries out `event` on the print preset `current`; the preset to select afterwards, when it changes.
    fn run_print_preset(&mut self, event: &ManagerEvent, current: &str) -> Result<Option<String>, String>;

    /// The registration point of the Transform panel on the selection's box square to the page: the `origin` param of a
    /// transform along the page's axes.
    fn page_reference_origin(&mut self) -> Value;
}
