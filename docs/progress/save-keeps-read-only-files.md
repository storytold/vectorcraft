Save leaves a read-only file as it is. It replaced such a file when the folder could be written and reported the document as saved. In the window, Save now offers Save As. Scripts, batches and agents get `READ_ONLY_LOCATION`, as they already did for a save of several files.

When single settings in `config.toml` cannot be read at the start, the message in the status bar names them, and the file as it was is kept beside it as `config.broken-<time>.toml`. The next saves replaced the only copies of those values.
