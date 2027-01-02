# Recovery copies are removed in the background

- The desktop app removes the Data Recovery copy of a document on another thread after the document is saved, reverted or closed. The window goes on drawing when the recovery folder is on a drive that does not answer.
- Until the copy is gone it is neither listed nor offered, and it cannot be restored or discarded by its name. Changes made meanwhile go into another copy. A removal that failed is tried again about once a minute.
- When the app quits, it waits two seconds at most for the removals. A copy that is still there after that is offered at the next start.
