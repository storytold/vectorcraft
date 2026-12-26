# Current plug-in runs in UI inspection

`ui.inspect` and `ui_inspect` now include `pluginRuns`, separate from the existing
`background` list of saves and exports. It lists filter runs still pending on the
connected UI, including runs continued in the background. Each entry contains
the installed module's `plugin` ID, its display `label`, `progress` (a fraction
from 0 to 1, or null while unknown), `hidden`, `cancelRequested`, and
`holdsDocuments`.

Reading the list does not poll workers, apply their output, change the document,
or request cancellation. Several runs of one module remain separate entries;
the module ID is not a job handle. A cancellation request is not a terminal
state. Runs disappear when the existing backend retires them after completion,
failure or cancellation; this is not a completed-result journal. The existing
global `plugin.cancelRuns` and `plugin.hideRuns` commands keep their behavior.

The regression uses installed modules and manually driven workers to cover
independent progress for two runs of the same module, hidden and cancellation
flags, successful completion, and a worker holding the documents while calling
commands. Inspection itself must leave document history unchanged.
