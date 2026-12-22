# Retried stored plug-ins are checked once open

On Linux, Android, Apple platforms and Windows, `plugin.retry` of a file in the plug-in store checks the file by its
real path each time the load opens it. A refused file is not read. The reply gives the reason, and `plugin.list` shows
a reason that names no path. On other systems, such as FreeBSD, only the file's path is checked, before it is opened.
On Unix the load doesn't wait for a writer when a named pipe is in the file's place, and neither does `plugin.install`
when it reads the stored module it replaces. Both read only a regular file.
