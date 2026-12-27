//! The seed of the property tests.
//!
//! `[env]` in `.cargo/config.toml` gives every `cargo test` and `cargo nextest run` one fixed
//! [`VAR`], so a change is tested with the same inputs as the commit it starts from. The scheduled
//! runs look for new failures: `cargo xtask` gives their commands the number of the workflow run as
//! the seed, which replaces the value of `[env]`. A new attempt of the same run keeps its number, so
//! it repeats the same inputs.

use std::process::Command;

/// The variable proptest reads the seed of its random numbers from.
pub const VAR: &str = "PROPTEST_RNG_SEED";

/// Gives `c` the seed of this run when GitHub Actions started it on a schedule.
pub fn set(c: &mut Command) {
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if let Some(seed) = scheduled(&var("GITHUB_EVENT_NAME"), &var("GITHUB_RUN_ID")) {
        c.env(VAR, seed.to_string());
    }
}

/// The seed of a workflow run that `event` started, with the number `run`; `None` when the fixed seed
/// applies.
fn scheduled(event: &str, run: &str) -> Option<u64> {
    (event == "schedule").then(|| run.parse().ok()).flatten()
}

/// The seed that [`set`] gave `c`.
fn seed_of(c: &Command) -> Option<String> {
    c.get_envs().find(|(name, _)| *name == VAR).and_then(|(_, value)| Some(value?.to_string_lossy().into_owned()))
}

/// The command line `what` of `c`, with the seed that [`set`] gave it, so that the printed line
/// repeats the run.
pub fn shown(c: &Command, what: &str) -> String {
    seed_of(c).map_or_else(|| what.to_owned(), |seed| format!("{VAR}={seed} {what}"))
}

/// How to repeat one test of the run `c`, for a run whose own command needs a nextest archive that
/// only the workflow run has; `None` when the fixed seed applies.
pub fn repeat_one(c: &Command) -> Option<String> {
    seed_of(c).map(|seed| format!("to repeat a property test that fails: {VAR}={seed} cargo nextest run -p <its crate> <its name>"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_scheduled_run_gets_a_seed_of_its_own() {
        assert_eq!(scheduled("schedule", "20512345678"), Some(20_512_345_678));
        for event in ["pull_request", "push", "workflow_dispatch", ""] {
            assert_eq!(scheduled(event, "20512345678"), None, "{event}");
        }
        assert_eq!(scheduled("schedule", ""), None, "no number: the fixed seed applies");
    }

    #[test]
    fn the_printed_command_repeats_the_seed() {
        let mut c = Command::new("cargo");
        assert_eq!(shown(&c, "cargo nextest run -p x"), "cargo nextest run -p x");
        assert_eq!(repeat_one(&c), None);
        c.env(VAR, "77");
        assert_eq!(shown(&c, "cargo nextest run -p x"), "PROPTEST_RNG_SEED=77 cargo nextest run -p x");
        assert_eq!(
            repeat_one(&c).as_deref(),
            Some("to repeat a property test that fails: PROPTEST_RNG_SEED=77 cargo nextest run -p <its crate> <its name>")
        );
    }
}
