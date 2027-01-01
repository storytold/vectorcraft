//! `cargo xtask design-lint`: the syntax half of the suite's design lint (`craft-design-lint` in craft-libs) over the
//! interface's sources.
//!
//! It reads the folders that `design-lint.toml` names for literal sizes, named colour constants, changes to egui's
//! style and the other rules of the crate's README, and holds the count of each file and rule at the one in
//! `design-lint.baseline.toml`. A count may fall and never rise: new code takes its sizes and colours from the theme's
//! tokens, or marks content that is not chrome with `// design: allow(<reason>)`.
//!
//! The other half, the `clippy.toml` entries that refuse stock egui widgets, is not checked here: the file does not
//! carry the whole generated block yet (#17142).

use std::path::Path;

use craft_design_lint::{Baseline, Config, check};

/// What the check reads, beside the workspace root.
const CONFIG: &str = "design-lint.toml";
/// The finding counts the sources had when the check was added, or when they last fell.
const BASELINE: &str = "design-lint.baseline.toml";
/// The first lines of the baseline file.
const HEADER: &str = "\
# The design-lint findings of the interface's sources, per file and rule (`cargo xtask design-lint`).
# A count may fall and never rise. `cargo xtask design-lint --list` prints the findings, and `--write` records
# lower counts: use it after removing findings, never to admit one.
";

/// Runs the check, or with `--list` prints every finding, or with `--write` records the counts again.
pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let config = Config::load(&root.join(CONFIG)).map_err(|e| e.to_string())?;
    let report = check(&config, root).map_err(|e| e.to_string())?;
    let baseline = root.join(BASELINE);
    match args {
        [] => {
            let result = Baseline::load(&baseline).map_err(|e| e.to_string())?.check(&report);
            print!("{}", result.render());
            if result.exit_code() == 0 { Ok(()) } else { Err(format!("design-lint findings above {BASELINE}")) }
        }
        ["--list"] => {
            print!("{}", report.render_with_table());
            Ok(())
        }
        ["--write"] => {
            std::fs::write(&baseline, Baseline::from_report(&report).to_toml_with_header(HEADER))
                .map_err(|e| format!("{}: {e}", baseline.display()))?;
            println!("wrote {BASELINE}: {}", report.summary_line());
            Ok(())
        }
        _ => Err(format!("`design-lint` takes --list or --write, got `{}`", args.join(" "))),
    }
}
