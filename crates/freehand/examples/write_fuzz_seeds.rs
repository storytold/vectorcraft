//! Write the synthetic corpus for the FreeHand reader fuzz target.
#![forbid(unsafe_code)]

use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    let dir = env::args_os().nth(1).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "expected a seed directory"))?;
    let dir = PathBuf::from(dir);
    fs::create_dir_all(&dir)?;
    for (name, bytes) in vectorcraft_freehand::synth::fuzz_seeds() {
        fs::write(dir.join(name), bytes)?;
    }
    Ok(())
}
