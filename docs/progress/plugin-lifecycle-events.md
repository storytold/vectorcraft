# Plug-in document lifecycle events

Adds generic `document.activated` and `document.closed` subscriptions for settled document identity transitions.
The existing read-only event handlers receive the event name and document UID.
Lifecycle observations preserve command and script rollback boundaries and use the existing bounded delivery queue.
Regression cases cover activation, closing, tab identity, transaction rollback and handler authority.
Before rebasing onto current main, build-host validation passed 313 plug-in tests and 14,710 engine library tests (14 existing skips).
After a test-only lint correction, all 57 event tests passed again on the final source.
Strict changed-crate Clippy, workspace checks, formatting and repository consistency checks passed.
