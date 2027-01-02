//! A label job: its bytes, its commands as text, and what ends it when only a part was sent.

use crate::Bitmap;

/// What is sent to a printer to print a label.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Job {
    pub(crate) bytes: Vec<u8>,
    pub(crate) transcript: Vec<String>,
    pub(crate) units: Vec<Unit>,
    pub(crate) commit: usize,
    pub(crate) cancel: &'static [u8],
}

/// A command that the printer has to receive whole before it reads another one: the bytes from
/// `start` to `end`, of which those from `data` on are a picture that `blank` leaves white.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unit {
    start: usize,
    data: usize,
    end: usize,
    blank: u8,
}

impl Job {
    /// The job as the printer reads it.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The job's commands as text, one a line, with the data of a picture as its size.
    pub fn transcript(&self) -> &[String] {
        &self.transcript
    }

    /// The bytes that can go out before the job can no longer be canceled: the commands after them
    /// tell the printer to print.
    pub fn commit(&self) -> usize {
        self.commit
    }

    /// What to send after the first `sent` bytes so that the printer drops the job and is ready for
    /// another one: the rest of the command it is reading, with a blank picture, and the
    /// language's cancel command. An ESC/POS printer has printed the picture as far as it got it.
    pub fn drop_rest(&self, sent: usize) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(unit) = self.units.iter().find(|u| u.start < sent && sent < u.end) {
            out.extend_from_slice(self.bytes.get(sent..unit.data).unwrap_or_default());
            out.resize(out.len() + unit.end - sent.max(unit.data), unit.blank);
        }
        out.extend_from_slice(self.cancel);
        out
    }

    /// Adds `command` as a line of text.
    pub(crate) fn line(&mut self, command: String) {
        self.bytes.extend_from_slice(command.as_bytes());
        self.bytes.extend_from_slice(b"\r\n");
        self.transcript.push(command);
    }

    /// Adds the binary command `bytes`, shown as `name`.
    pub(crate) fn binary(&mut self, name: String, bytes: &[u8]) {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(bytes);
        let end = self.bytes.len();
        self.units.push(Unit { start, data: end, end, blank: 0 });
        self.transcript.push(name);
    }

    /// Adds a command of `head` and the raw `rows` of a picture, shown as `name`. A black dot is a
    /// bit that differs from those of `blank`.
    pub(crate) fn picture(&mut self, name: String, head: &[u8], rows: &[&[u8]], blank: u8) {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(head);
        let data = self.bytes.len();
        self.bytes.extend(rows.iter().flat_map(|row| row.iter()).map(|byte| byte ^ blank));
        self.units.push(Unit { start, data, end: self.bytes.len(), blank });
        self.transcript.push(name);
    }
}

/// The rows of `label` from the first to the last one with a black dot, in strips of at most
/// `most_bytes` bytes, each with the place of its first row.
pub(crate) fn strips<'a>(label: &'a Bitmap, most_bytes: usize) -> Vec<(usize, Vec<&'a [u8]>)> {
    let rows: Vec<&'a [u8]> = label.rows().collect();
    let marked = |row: &&[u8]| row.iter().any(|b| *b != 0);
    let first = rows.iter().position(marked).unwrap_or(0);
    let end = rows.iter().rposition(marked).map_or(0, |last| last + 1);
    let most = (most_bytes / label.row_bytes().max(1)).max(1);
    let strips = rows.get(first..end).unwrap_or_default().chunks(most);
    strips.enumerate().map(|(i, strip)| (first + i * most, strip.to_vec())).collect()
}
