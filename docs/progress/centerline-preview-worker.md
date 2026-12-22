# Centerline preview in the background

The Centerline dialog traces its Preview on a thread of its own, so a fine tolerance or a large shape no longer holds up
the window. The artwork or the last preview stays on show until the new one is ready. A change of a value, the selection
or the document cancels the trace in progress, as do Preview off and Cancel, and only the newest values show. A refusal
appears in the status bar. OK waits for the trace of the dialog's values and records one undo step. The web build traces
the preview at once.
