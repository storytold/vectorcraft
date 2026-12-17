//! Reading and writing a GCC cutter's panel settings over a [`Port`]: the queries and commands of
//! [`crate::gcc`], sent one at a time.
//!
//! A query is sent once what arrived before it has been dropped, and its reply must end with a LF.
//! A timeout or [`gcc::MAX_REPLY_LEN`] bytes without a LF rejects the reply. These are
//! VectorCraft's own rules; none has been tried on a cutter.

use std::io;

use crate::gcc::{self, Conditions, Media, PanelSettings, Query, Series};
use crate::send::{Control, Port};

/// What a cutter reported of its panel.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// The panel settings.
    pub conditions: Conditions,
    /// The model name, when its reply could be read.
    pub model: Option<String>,
    /// The loaded media's size, when its reply could be read.
    pub media: Option<Media>,
    /// Why each reply that could not be read was refused.
    pub unread: Vec<String>,
}

/// Why reading or writing the panel stopped.
#[derive(Debug, thiserror::Error)]
pub enum PanelError {
    #[error("could not open the connection: {0}")]
    Open(io::Error),
    #[error("could not write to the cutter: {0}")]
    Write(io::Error),
    #[error("could not read the cutter's reply: {0}")]
    Read(io::Error),
    #[error("could not close the connection: {0}")]
    Close(io::Error),
    #[error("reading the panel settings needs a connection the cutter can answer on")]
    NoReplies,
    #[error("the cutter did not answer the {0} query")]
    NoAnswer(&'static str),
    #[error("{0}")]
    Invalid(#[from] crate::Error),
    #[error("the panel request was canceled")]
    Canceled,
}

/// The name of `query` in an error.
fn named(query: Query) -> &'static str {
    match query {
        Query::Conditions => "panel settings",
        Query::Scale => "scale",
        Query::Model => "model name",
        Query::Holder => "blade holder",
        Query::Media => "media size",
    }
}

/// Opens a port with `open`, asks the cutter for its model name, its panel settings and the loaded
/// media's size, and closes the port. A model name or media size whose reply cannot be parsed is
/// left out and listed in [`Report::unread`]; a missing or incomplete reply, a connection error or
/// panel settings that cannot be parsed are an error. A cancel received during a device read
/// stops the request when that read returns.
pub fn read<P: Port>(open: impl FnOnce() -> io::Result<P>, control: &Control) -> Result<Report, PanelError> {
    if control.canceled() {
        return Err(PanelError::Canceled);
    }
    let mut port = open().map_err(PanelError::Open)?;
    let report = if port.answers() { read_on(&mut port, control) } else { Err(PanelError::NoReplies) };
    let closed = port.close();
    let report = report?;
    closed.map_err(PanelError::Close)?;
    Ok(report)
}

fn read_on<P: Port>(port: &mut P, control: &Control) -> Result<Report, PanelError> {
    let mut unread = Vec::new();
    let model = kept(&mut unread, Query::Model, gcc::parse_model(&ask(port, Query::Model, control)?));
    let conditions = gcc::parse_conditions(&ask(port, Query::Conditions, control)?)?;
    let media = kept(&mut unread, Query::Media, gcc::parse_media(&ask(port, Query::Media, control)?));
    Ok(Report { conditions, model, media, unread })
}

/// The value `parsed` from `query`'s reply, or `None` with the reason added to `unread`.
fn kept<T>(unread: &mut Vec<String>, query: Query, parsed: Result<T, crate::Error>) -> Option<T> {
    parsed.map_err(|e| unread.push(format!("{}: {e}", named(query)))).ok()
}

/// Opens a port with `open`, writes `settings` to a cutter of `series` and closes the port.
/// Settings the cutter does not take are refused before the port is opened.
pub fn write<P: Port>(open: impl FnOnce() -> io::Result<P>, series: Series, settings: &PanelSettings, control: &Control) -> Result<(), PanelError> {
    let bytes = gcc::panel_settings(series, settings)?;
    if control.canceled() {
        return Err(PanelError::Canceled);
    }
    let mut port = open().map_err(PanelError::Open)?;
    let written = if control.canceled() { Err(PanelError::Canceled) } else { port.write_all(&bytes).map_err(PanelError::Write) };
    let closed = port.close();
    written?;
    closed.map_err(PanelError::Close)
}

/// Sends `query` and reads its reply.
fn ask<P: Port>(port: &mut P, query: Query, control: &Control) -> Result<Vec<u8>, PanelError> {
    if control.canceled() {
        return Err(PanelError::Canceled);
    }
    // Bytes that are not a reply to this query.
    port.discard_input().map_err(PanelError::Read)?;
    if control.canceled() {
        return Err(PanelError::Canceled);
    }
    port.write_all(query.bytes()).map_err(PanelError::Write)?;
    let mut reply = vec![0u8; gcc::MAX_REPLY_LEN];
    let mut len = 0;
    while len < reply.len() {
        if control.canceled() {
            return Err(PanelError::Canceled);
        }
        let read = port.read(reply.get_mut(len..).unwrap_or_default());
        if control.canceled() {
            return Err(PanelError::Canceled);
        }
        let n = read.map_err(PanelError::Read)?;
        if n == 0 {
            break;
        }
        len += n;
        if let Some(end) = reply.get(..len).and_then(|got| got.iter().position(|&b| b == b'\n')) {
            // What follows the LF belongs to no reply.
            len = end + 1;
            break;
        }
    }
    if len == 0 {
        return Err(PanelError::NoAnswer(named(query)));
    }
    reply.truncate(len);
    if !reply.ends_with(b"\n") {
        return Err(PanelError::Read(io::Error::new(io::ErrorKind::InvalidData, format!("the {} reply is incomplete: missing LF", named(query)))));
    }
    Ok(reply)
}

#[cfg(test)]
mod tests;
