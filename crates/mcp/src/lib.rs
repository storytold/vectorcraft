//! VectorCraft's MCP server.
//!
//! [Model Context Protocol](https://modelcontextprotocol.io) over stdio: newline-delimited
//! JSON-RPC 2.0, hand-written (no async runtime). The server exposes VectorCraft as a set of MCP
//! tools and resources and forwards everything to a [`Backend`]:
//!
//! - [`agents::LiveBackend`] (plain `vectorcraft-cli mcp`) sends each call to the open window
//!   while the person lets agents use VectorCraft (its own “Let AI agents use this window”, or the ArtCraft Launcher's
//!   switch with the suite's `AI-MCP` flag), through the connection file
//!   the window publishes ([`agents::Window`]). While agents may not use it, calls go to a
//!   [`Headless`] session; while they may but VectorCraft is closed, the closed-app choice of
//!   Preferences › AI Integrations (or `--when-closed`) starts the app, uses a headless session in
//!   the agent folders, or answers with an error.
//! - [`Remote`] talks to a running desktop app through its loopback JSON-lines control channel
//!   (`vectorcraft --control 7979`, `vectorcraft-cli mcp --connect`, deprecated): one
//!   `{"id","method","params"}` line in, one `{"id","ok","result"|"error"}` line out.
//! - [`Headless`] hosts an in-process [`vectorcraft_engine::Session`] and implements the same
//!   control-channel method names itself (rendering screenshots with `vectorcraft-render`), so agents
//!   can draw and look at the result without a window.
//!
//! Entry points: [`Server::serve`] (stdio loop) and [`Server::handle_line`] (one message).
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod agents;
mod backend;
mod headless;
#[cfg(all(feature = "http", not(target_arch = "wasm32")))]
pub mod http;
mod intake;
pub mod logging;
mod prompts;
mod resources;
mod server;
mod tools;
mod ui_catalog;

pub use backend::{Backend, Remote, control_token};
pub use headless::Headless;
pub use prompts::{PROMPTS, PromptArg, PromptDef};
pub use resources::{DOC_JSON_URI, DOC_URI, TEMPLATES};
pub use server::{PROTOCOL_VERSION, Server};
pub use tools::{ToolResult, call_tool, tool_definitions};

/// Default control-channel address of the desktop app.
pub const DEFAULT_ADDR: &str = "127.0.0.1:7979";

#[cfg(test)]
mod tests;
