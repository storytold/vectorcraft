//! How a job that was canceled part way ends: with the command it was in, and then with the head up.

use craft_plotter::gpgl::ETX;

use crate::{CAMM_ENTER, CAMM_RESET, CAMM_UEL, Language};

/// What is still sent of a canceled job.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Ending {
    /// The job is sent up to this byte: the end of the command it was in.
    pub(crate) at: usize,
    /// What follows it: the commands that lift the head and end the job, without those that the job
    /// has sent already.
    pub(crate) then: Vec<u8>,
}

/// How `job`, written in `language`, ends when it is canceled after `sent` bytes. Nothing more is
/// sent of a job of which nothing was sent.
pub(crate) fn ending(language: Language, job: &[u8], sent: usize) -> Ending {
    let sent = sent.min(job.len());
    if sent == 0 {
        return Ending { at: 0, then: Vec::new() };
    }
    let end = if matches!(language, Language::Gpgl | Language::Silhouette(_)) { ETX } else { b'\n' };
    let start = job.iter().take(sent).rposition(|b| *b == end).map_or(0, |i| i + 1);
    let line_end = job.iter().skip(sent).position(|b| *b == end).map_or(job.len(), |i| sent + i + 1);
    let begun = start < sent;
    if begun
        && language == Language::Dmpl
        && let Some(at) = pair_end(job, start, sent, line_end)
    {
        return Ending { at, then: b"\nU0,0\n@\n".to_vec() };
    }
    let at = if begun { line_end } else { sent };
    let whole = job.get(..at).unwrap_or_default();
    let last = || whole.rsplit(|b| *b == end).find(|command| !command.is_empty()).unwrap_or_default();
    let then = match language {
        Language::Hpgl => match last() {
            b"SP0;" => Vec::new(),
            b"PU;" => b"SP0;\n".to_vec(),
            _ => b"PU;\nSP0;\n".to_vec(),
        },
        Language::Dmpl => match last() {
            b"@" => Vec::new(),
            b"U0,0" => b"@\n".to_vec(),
            _ => b"U0,0\n@\n".to_vec(),
        },
        Language::Gpgl | Language::Silhouette(_) => lift(whole),
        Language::Camm(_) => camm(whole),
    };
    Ending { at, then }
}

/// In the DMPL command `D x,y,x,y…` from `start` to `line_end`, the end of the first pair that ends
/// at `sent` or after it, or `None` when that is the command's last pair.
fn pair_end(job: &[u8], start: usize, sent: usize, line_end: usize) -> Option<usize> {
    let command = job.get(start..line_end)?;
    if command.first() != Some(&b'D') {
        return None;
    }
    let commas = command.iter().enumerate().filter(|(_, b)| **b == b',').map(|(i, _)| start + i);
    commas.skip(1).step_by(2).find(|at| *at >= sent)
}

/// The GP-GL move that lifts the head where `whole` left it down: to the last point that was sent.
fn lift(whole: &[u8]) -> Vec<u8> {
    let last = whole.rsplit(|b| *b == ETX).find(|command| matches!(command.first(), Some(b'M' | b'D')));
    match last.and_then(|command| command.strip_prefix(b"D")) {
        Some(point) => [b"M", point, &[ETX]].concat(),
        None => Vec::new(),
    }
}

/// The CAMM-GL III lines that lift the head and, for a job in a PJL header, close it. Before the
/// header has entered CAMM-GL III, only the lines that close it.
fn camm(whole: &[u8]) -> Vec<u8> {
    let sent = |line: &str| whole.split(|b| *b == b'\n').any(|l| l.strip_suffix(b"\r") == Some(line.as_bytes()));
    let header = whole.starts_with(b"\x1b");
    let lines = [
        ("PU;", !header || sent(CAMM_ENTER)),
        // The head must not be lifted after the header is closed, which needs it lifted already.
        (CAMM_UEL, header),
        (CAMM_RESET, header),
    ];
    let left = lines.into_iter().filter(|(line, needed)| *needed && !sent(line));
    left.flat_map(|(line, _)| [line.as_bytes(), b"\r\n"].concat()).collect()
}

#[cfg(test)]
mod tests;
