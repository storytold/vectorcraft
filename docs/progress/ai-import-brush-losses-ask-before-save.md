# Saving over a `.ai` or EPS file whose brushes weren't all read

A `.ai` or EPS file whose brushes are left out of the Brushes panel, or come in without some of their settings, is written over only after a question. A save or export to the file's own path needs `acknowledgeLoss: true`, and the desktop app asks first. There is one question for each save, whatever the number of brushes. It quotes up to three notes and says how many more there are. Another file is written without the question. A brush of a placed EPS file isn't counted, because the document keeps that file.

Before, only the notes at opening told of these brushes, and a save over the file lost them without asking. Tests: `crates/eps-read/src/import/ai/tests.rs` and `crates/engine-tests-files/src/cmd/fileio/tests_aiimport.rs`.
