# Retried stored plug-ins are checked once open

`plugin.retry` of a file in the plug-in store checks the file by its real path each time the load opens it.
A refused file is not read. The reply gives the reason, and `plugin.list` shows a reason that names no path.
On Unix the load doesn't wait for a writer when a named pipe is in the file's place.
