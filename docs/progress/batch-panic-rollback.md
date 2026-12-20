A `command.batch` whose step panics now rolls back as it does after a step that returns an error: documents the steps closed come back, ones they opened are closed, and the clipboard and the new-art paints are as they were before the batch.
The session also leaves the batch, or the preview of a batch with `discard: true`, so a later batch is one undo step and one journal entry as usual.
