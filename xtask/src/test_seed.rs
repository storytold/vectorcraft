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

/// The file with the fixed seed.
const CONFIG: &str = include_str!("../../.cargo/config.toml");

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

/// The seed of `c` when it is not the fixed one: from [`set`], or else `inherited` from the
/// environment. Cargo gives `cargo xtask` the fixed seed there when the shell exports none. With a
/// value that is not a number, proptest takes a random seed, which no command repeats.
fn seed_of(c: &Command, inherited: Option<String>) -> Option<String> {
    match c.get_envs().find(|(name, _)| *name == VAR) {
        Some((_, value)) => Some(value?.to_string_lossy().into_owned()),
        None => inherited.filter(|seed| seed.parse::<u64>().is_ok_and(|seed| Some(seed) != fixed(CONFIG))),
    }
}

/// The seed that the text of a Cargo configuration sets, when it is a number that the environment
/// can replace, which the scheduled runs do.
pub fn fixed(config: &str) -> Option<u64> {
    let mut in_env = false;
    for line in config.lines().map(|line| line.split('#').next().unwrap_or_default().trim()) {
        if line.starts_with('[') {
            in_env = line == "[env]";
        } else if let Some(value) = line.strip_prefix(VAR).and_then(|rest| rest.trim_start().strip_prefix('=')).filter(|_| in_env) {
            return value.trim().strip_prefix('"')?.strip_suffix('"')?.parse().ok();
        }
    }
    None
}

/// The command line `what` of `c`, with its seed when that is not the fixed one, so that the printed
/// line repeats the run.
pub fn shown(c: &Command, what: &str) -> String {
    seed_of(c, std::env::var(VAR).ok()).map_or_else(|| what.to_owned(), |seed| format!("{VAR}={seed} {what}"))
}

/// How to repeat one test of the run `c`, for a run whose own command needs a nextest archive that
/// only the workflow run has; `None` when the fixed seed applies.
pub fn repeat_one(c: &Command) -> Option<String> {
    seed_of(c, std::env::var(VAR).ok())
        .map(|seed| format!("to repeat a property test that fails: {VAR}={seed} cargo nextest run -p <its crate> <its name>"))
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
    fn a_seed_of_the_shell_is_shown_and_the_fixed_one_is_not() {
        let mut c = Command::new("cargo");
        assert_eq!(seed_of(&c, Some("99".to_owned())).as_deref(), Some("99"));
        assert_eq!(seed_of(&c, Some(fixed(CONFIG).unwrap().to_string())), None);
        assert_eq!(seed_of(&c, Some("random".to_owned())), None);
        assert_eq!(seed_of(&c, None), None);
        c.env(VAR, "77");
        assert_eq!(seed_of(&c, Some("99".to_owned())).as_deref(), Some("77"));
        c.env_remove(VAR);
        assert_eq!(seed_of(&c, Some("99".to_owned())), None);
    }

    #[test]
    fn the_printed_command_repeats_the_seed() {
        let mut c = Command::new("cargo");
        // The run of this test can have a seed of its own.
        c.env_remove(VAR);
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
